//! Document operations: open/save, edits, and undo/redo.

use super::app::*;
use super::win32::*;
use super::disk::Stamp;
use super::recovery::Orphan;
use crate::editor::{self, EditAction, TextEdit};
use crate::pdfium::{PdfDocument, PdfFormEnv, RectF};
use std::path::Path;
use std::ptr;
use std::time::Instant;

const PDF_FILTER: &str = "PDF documents (*.pdf)\0*.pdf\0All files (*.*)\0*.*\0";

// ---------------------------------------------------------------------------
// Open / save
// ---------------------------------------------------------------------------

/// Asks to save unsaved changes. Returns false if the user cancelled.
pub fn confirm_discard(app: &mut App) -> bool {
    commit_editor(app);
    commit_gizmo(app);
    app.blur_form();
    let Some(doc) = &app.doc else { return true };
    if !doc.is_dirty() {
        return true;
    }
    let msg = format!("Save changes to \"{}\" before closing it?", doc.name());
    match message_box(app.hwnd, "zPDF", &msg, MB_YESNOCANCEL | MB_ICONWARNING) {
        IDYES => save(app, false),
        IDNO => true,
        _ => false,
    }
}

pub fn prompt_open(app: &mut App) {
    if !confirm_discard(app) {
        return;
    }
    if let Some(path) = file_dialog(app.hwnd, false, "Open PDF", PDF_FILTER, None, None) {
        open_file(app, &path);
    }
}

pub fn open_file(app: &mut App, path: &Path) {
    open_source(app, OpenSource::File(path.to_path_buf()), None);
}

/// Opens an entry of the recent list, which may point at a file that has since gone away.
pub fn open_recent(app: &mut App, path: &Path) {
    if !confirm_discard(app) {
        return;
    }
    if !path.is_file() {
        let msg = format!("\"{}\" can't be found. It may have been moved, renamed or deleted, or its drive isn't connected.\n\nRemove it from the recent list?", path.display());
        if message_box(app.hwnd, "zPDF", &msg, MB_YESNO | MB_ICONWARNING) == IDYES {
            app.recent = super::settings::remove_recent(path);
            app.invalidate();
        }
        return;
    }
    open_file(app, path);
}

/// Opens a document in place of the current one. Returns false if it couldn't be opened or is
/// waiting for a password.
fn open_source(app: &mut App, source: OpenSource, password: Option<&str>) -> bool {
    // Looked at before reading, so a change made meanwhile is noticed when saving.
    let (file, stamp) = match &source {
        OpenSource::File(p) => (p.clone(), Stamp::of(p)),
        OpenSource::Recovered { copy, origin } => (copy.clone(), origin.stamp),
    };
    let pdf = match app.pdfium.open_document(&file, password) {
        Ok(d) => d,
        Err(e) if e.contains(crate::pdfium::ERR_PASSWORD) => {
            show_prompt(app, PromptKind::OpenPassword(source), if password.is_some() { WRONG_PASSWORD } else { "" });
            return false;
        }
        Err(e) => {
            if matches!(source, OpenSource::Recovered { .. }) {
                app.recovery.abandon();
                close_prompt(app); // its password card is about a copy this window has let go of
            }
            let name = source.shown_path().map(|p| p.display().to_string()).unwrap_or_default();
            message_box(app.hwnd, "zPDF", &format!("Couldn't open \"{name}\".\n\n{e}"), MB_ICONERROR);
            return false;
        }
    };
    close_document(app, matches!(source, OpenSource::Recovered { .. }));
    let path = source.shown_path().cloned();
    let mut doc = Doc::new(pdf, path.clone(), stamp, password.map(str::to_string));
    let recovered = matches!(source, OpenSource::Recovered { .. });
    if recovered {
        doc.history.mark_never_saved(); // its content exists nowhere but in the recovery copy
    }
    app.doc = Some(doc);
    // Come back to where the reader left off.
    let pos = path.as_deref().and_then(super::settings::position);
    if let Some(p) = pos {
        app.fit = match p.fit {
            1 => Fit::Width,
            2 => Fit::Page,
            _ => Fit::None,
        };
        app.zoom = p.zoom.clamp(super::view::MIN_ZOOM, super::view::MAX_ZOOM);
    }
    app.structure_changed();
    if app.fit != Fit::None {
        app.relayout();
    }
    if let Some(p) = pos {
        let page = p.page.min(app.page_count().saturating_sub(1));
        app.go_to_page(page);
        app.scroll_y = app.target_y.round() as i32;
    }
    if let (Some(p), false) = (&path, recovered) {
        app.recent = super::settings::add_recent(p);
    }
    if app.search.open {
        super::search::run(app);
    }
    restart_with(path.as_deref());
    if recovered {
        app.toast("Your unsaved changes are back. Save to keep them.", ToastKind::Success);
    }
    true
}

/// Lets go of the open document without asking. Its recovery copy goes too, unless that copy is
/// what is being opened next.
fn close_document(app: &mut App, keep_recovery: bool) {
    remember_position(app);
    cancel_editor(app);
    app.gizmo = None;
    app.selection.clear();
    app.sel_text = None; // holds a page of the old document
    app.drag = Drag::None;
    app.hover_link = None;
    app.hover_text = None;
    app.over_form_field = false;
    app.back_stack.clear();
    app.outline_scroll = 0;
    app.doc = None; // with its form environment, before another document opens
    app.scroll_x = 0;
    app.scroll_y = 0;
    app.target_y = 0.0;
    app.went_to = None;
    app.sidebar_scroll = 0;
    if !keep_recovery {
        app.recovery.clear();
    }
}

/// Closes the document and returns to the start screen.
pub fn close(app: &mut App) {
    if !confirm_discard(app) {
        return;
    }
    if app.search.open {
        super::search::close(app);
    }
    close_document(app, false);
    app.tool = Tool::Pan;
    app.structure_changed();
    restart_with(None);
}

// ---------------------------------------------------------------------------
// Recovery
// ---------------------------------------------------------------------------

/// Tells Windows how to bring this window back after an update or restart closes it.
pub fn restart_with(path: Option<&Path>) {
    match path {
        Some(p) => register_restart("--open", p.as_os_str()),
        None => register_restart("", "".as_ref()),
    }
}

fn register_restart(option: &str, value: &std::ffi::OsStr) {
    const NOT_AFTER_CRASH_OR_HANG: u32 = 3;
    const MAX_COMMAND_LINE: usize = 1024;
    let mut args: Vec<u16> = Vec::new();
    if !option.is_empty() {
        args.extend(format!("{option} \"").encode_utf16());
        args.extend(wide_os(value).into_iter().take_while(|&c| c != 0));
        args.push(b'"' as u16);
    }
    args.push(0);
    if args.len() > MAX_COMMAND_LINE {
        args = vec![0];
    }
    unsafe { RegisterApplicationRestart(args.as_ptr(), NOT_AFTER_CRASH_OR_HANG) };
}

/// The document's bytes for a recovery copy. Text in the field being filled in right now isn't
/// part of the document until the field is left, so it is entered into the copy instead of
/// disturbing the person typing.
fn recovery_bytes(app: &mut App) -> Result<Vec<u8>, String> {
    let doc = app.doc.as_mut().ok_or("no document")?;
    let bytes = doc.pdf.save_to_bytes()?;
    let typing = doc.form_focus.and_then(|p| {
        let (page, form) = doc.page_and_form(p)?;
        form?.focused_text(page).map(|(field, text)| (p, field, text))
    });
    let Some((page, field, text)) = typing else { return Ok(bytes) };
    let copy = app.pdfium.open_document_from_bytes(bytes, doc.password.as_deref())?;
    let form = copy.init_form_env().ok_or("this form can't be filled in")?;
    form.fill_field(&copy.load_page(page)?, field, &text);
    copy.save_to_bytes()
}

/// Runs every few seconds: keeps the recovery copy of unsaved work up to date, preferably while
/// the user pauses.
pub fn recovery_tick(app: &mut App) {
    const PAUSE_MS: u32 = 1500;
    let busy = !matches!(app.drag, Drag::None) || unsafe { IsWindowEnabled(app.hwnd) } == 0;
    let mut last = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    let idle = unsafe { GetLastInputInfo(&mut last) == 0 || GetTickCount().wrapping_sub(last.dwTime) >= PAUSE_MS };
    let Some(doc) = &app.doc else { return };
    if !doc.is_dirty() {
        // Undone back to what is on disk: there is nothing left to recover.
        app.recovery.clear_if_any();
        return;
    }
    let (state, origin) = (doc.state(), doc.origin());
    if busy || !(idle || app.recovery.overdue()) || !app.recovery.due(state) {
        return;
    }
    let start = Instant::now();
    if let Ok(bytes) = recovery_bytes(app) {
        app.recovery.store(state, bytes, &origin, start.elapsed());
    }
}

/// Windows is about to close zPDF. Unsaved work goes into the recovery copy; returns false if
/// that failed and the user should decide.
pub fn prepare_for_shutdown(app: &mut App) -> bool {
    commit_editor(app);
    commit_gizmo(app);
    app.blur_form();
    let Some(doc) = &app.doc else { return true };
    if !doc.is_dirty() {
        app.recovery.clear_if_any();
        return true;
    }
    let saved = app.recovery.holds(doc.state())
        || doc.pdf.save_to_bytes().is_ok_and(|b| app.recovery.store_now(doc.state(), &b, &doc.origin()).is_ok());
    if saved {
        // If Windows or an update starts zPDF again, each window goes straight back to its own work.
        register_restart("--recover", app.recovery.id().as_ref());
    }
    saved
}

/// Brings back one recovered document in this window.
pub fn restore(app: &mut App, id: &str) {
    let origin = app.recovery.origin_of(id);
    match app.recovery.adopt(id) {
        Ok(copy) => {
            open_source(app, OpenSource::Recovered { copy, origin }, None);
        }
        Err(_) => app.toast("Those changes are already open in another window", ToastKind::Info),
    }
}

/// At startup: offers unsaved work that an earlier session left behind. Returns true if this
/// window now shows some of it; further documents get windows of their own.
pub fn offer_recovery(app: &mut App) -> bool {
    // Several windows can start together; only one asks.
    let Some(_asking) = app.recovery.ask_first() else { return false };
    let orphans = app.recovery.orphans();
    if orphans.is_empty() {
        return false;
    }
    let names: Vec<String> = orphans.iter().take(6).map(|o| format!("    {}", o.name())).collect();
    let more = if orphans.len() > 6 { format!("\n    and {} more", orphans.len() - 6) } else { String::new() };
    let msg = format!(
        "zPDF closed before these changes were saved:\n\n{}{more}\n\nRestore them?\n\nYes: open them again\nNo: delete the unsaved changes\nCancel: ask me next time",
        names.join("\n")
    );
    match message_box(app.hwnd, "Restore unsaved changes", &msg, MB_YESNOCANCEL | MB_ICONINFORMATION) {
        IDYES => {
            // Another window may have taken some of them while the question was on screen.
            let left: Vec<String> = app.recovery.orphans().into_iter().map(|o| o.id).filter(|id| orphans.iter().any(|o| o.id == *id)).collect();
            let Some((first, others)) = left.split_first() else { return false };
            restore(app, first);
            for id in others {
                new_window(&["--recover".as_ref(), id.as_ref()]);
            }
            app.doc.is_some() || app.prompt.is_some()
        }
        IDNO => {
            orphans.iter().for_each(|o: &Orphan| app.recovery.discard(&o.id));
            false
        }
        _ => false,
    }
}

/// Starts another zPDF window.
pub fn new_window(args: &[&std::ffi::OsStr]) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(args).spawn();
    }
}

/// Records the current page and zoom for the open document (called before closing it).
pub fn remember_position(app: &App) {
    let Some(path) = app.doc.as_ref().and_then(|d| d.path.clone()) else { return };
    let fit = match app.fit {
        Fit::None => 0,
        Fit::Width => 1,
        Fit::Page => 2,
    };
    super::settings::save_position(&path, super::settings::Position { page: app.current_page(), zoom: app.zoom, fit });
}

// ---------------------------------------------------------------------------
// Prompt card (passwords, page ranges)
// ---------------------------------------------------------------------------

const WRONG_PASSWORD: &str = "That password didn't work. Try again.";

static mut OLD_PROMPT_PROC: isize = 0;

unsafe extern "system" fn prompt_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let app = super::app_ptr();
    if !app.is_null() {
        match (msg, wparam as i32) {
            (WM_KEYDOWN, VK_RETURN) => {
                submit_prompt(&mut *app);
                return 0;
            }
            (WM_KEYDOWN, VK_ESCAPE) => {
                cancel_prompt(&mut *app);
                return 0;
            }
            (WM_CHAR, 0x0D) | (WM_CHAR, 0x1B) => return 0,
            _ => {}
        }
    }
    CallWindowProcW(OLD_PROMPT_PROC, hwnd, msg, wparam, lparam)
}

/// Shows the card, or puts an error on the one that is already open.
fn show_prompt(app: &mut App, kind: PromptKind, error: &str) {
    if let Some(p) = &mut app.prompt {
        p.kind = kind;
        p.error = error.to_string();
        unsafe {
            if p.kind.is_password() {
                SetWindowTextW(p.edit, wide("").as_ptr());
            }
            SendMessageW(p.edit, EM_SETSEL, 0, -1);
            SetFocus(p.edit);
        }
        app.invalidate();
        return;
    }
    let style = WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL | if kind.is_password() { ES_PASSWORD } else { 0 };
    unsafe {
        let class = wide("EDIT");
        let h = CreateWindowExW(0, class.as_ptr(), wide("").as_ptr(), style, 0, 0, 0, 0, app.hwnd, ID_PROMPT as HMENU, GetModuleHandleW(ptr::null()), ptr::null_mut());
        if h.is_null() {
            return;
        }
        SendMessageW(h, WM_SETFONT, app.gfx.font(super::gfx::Font::Body) as WPARAM, 1);
        OLD_PROMPT_PROC = SetWindowLongPtrW(h, GWLP_WNDPROC, prompt_proc as *const () as isize);
        SetFocus(h);
        app.prompt = Some(Prompt { kind, edit: h, error: error.to_string(), card: RECT::default(), ok: RECT::default(), cancel: RECT::default() });
    }
    app.invalidate();
}

pub fn submit_prompt(app: &mut App) {
    let Some(p) = &app.prompt else { return };
    let (kind, text) = (p.kind.clone(), window_text(p.edit));
    match kind {
        PromptKind::OpenPassword(source) => {
            if open_source(app, source, Some(&text)) {
                close_prompt(app);
            }
        }
        PromptKind::InsertPassword { path, at } => {
            if insert_from(app, &path, at, Some(&text)) {
                close_prompt(app);
            }
        }
        PromptKind::ExtractPages => match crate::ranges::parse(&text, app.page_count()) {
            Ok(pages) => {
                close_prompt(app);
                extract_to_file(app, &pages);
            }
            Err(e) => show_prompt(app, kind, &e),
        },
    }
}

fn close_prompt(app: &mut App) {
    if let Some(p) = app.prompt.take() {
        unsafe {
            DestroyWindow(p.edit);
            SetFocus(app.hwnd);
        }
        app.invalidate();
    }
}

pub fn cancel_prompt(app: &mut App) {
    if let Some(Prompt { kind: PromptKind::OpenPassword(OpenSource::Recovered { .. }), .. }) = app.prompt {
        app.recovery.abandon(); // offer it again next time
    }
    close_prompt(app);
}

// ---------------------------------------------------------------------------
// Save
// ---------------------------------------------------------------------------

fn ask_save_path(app: &App, initial: &Path) -> Option<std::path::PathBuf> {
    file_dialog(app.hwnd, true, "Save PDF as", PDF_FILTER, Some("pdf"), Some(initial))
}

fn save_as_path(app: &App) -> Option<std::path::PathBuf> {
    let doc = app.doc.as_ref()?;
    let initial = doc.path.clone().unwrap_or_else(|| doc.name().into());
    ask_save_path(app, &initial)
}

/// Saves over the original or, with `save_as`, under a name the user picks. Returns true if the
/// document is on disk afterwards.
pub fn save(app: &mut App, save_as: bool) -> bool {
    commit_editor(app);
    commit_gizmo(app);
    app.blur_form();
    let Some(doc) = &app.doc else { return false };
    let mut target = if save_as { None } else { doc.path.clone() };
    if let Some(p) = &target {
        // Reasons to think twice before replacing the original.
        let question = if doc.stamp.is_some() && Stamp::of(p).is_some_and(|now| Some(now) != doc.stamp) {
            Some(format!("Another program has changed \"{}\" since you opened it.\n\nReplace it with your version?", doc.name()))
        } else if doc.warn_signed {
            Some(format!("\"{}\" has a digital signature. Saving your changes over it makes the signature invalid.\n\nReplace the signed original?", doc.name()))
        } else {
            None
        };
        if let Some(q) = question {
            let q = format!("{q}\n\nYes: replace it\nNo: save a copy under another name");
            match message_box(app.hwnd, "zPDF", &q, MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) {
                IDYES => {}
                IDNO => target = None,
                _ => return false,
            }
        }
    }
    let mut target = match target.or_else(|| save_as_path(app)) {
        Some(p) => p,
        None => return false,
    };
    loop {
        let Some(doc) = app.doc.as_mut() else { return false };
        let Err(e) = doc.pdf.save_to_file(&target) else { break };
        let msg = format!("Couldn't save \"{}\".\n\n{e}\n\nThe file may be open in another program, or you may not have permission to change it. Your changes are still here.\n\nSave a copy somewhere else?", target.display());
        if message_box(app.hwnd, "zPDF", &msg, MB_YESNO | MB_ICONERROR) != IDYES {
            return false;
        }
        match save_as_path(app) {
            Some(p) => target = p,
            None => return false,
        }
    }
    let Some(doc) = app.doc.as_mut() else { return false };
    doc.history.mark_saved();
    doc.form_dirty = false;
    doc.warn_signed = false;
    doc.stamp = Stamp::of(&target);
    doc.path = Some(target.clone());
    app.recovery.clear();
    app.recent = super::settings::add_recent(&target);
    restart_with(Some(&target));
    app.update_title();
    app.toast("Saved", ToastKind::Success);
    true
}

// ---------------------------------------------------------------------------
// Edit history
// ---------------------------------------------------------------------------

fn record(app: &mut App, action: EditAction) {
    if let Some(doc) = &mut app.doc {
        doc.history.push(action);
    }
}

fn action_page(a: &EditAction) -> Option<usize> {
    match a {
        EditAction::InsertTextRun { page_index, .. }
        | EditAction::InsertImage { page_index, .. }
        | EditAction::InsertStamp { page_index, .. }
        | EditAction::HighlightAnnot { page_index, .. } => Some(*page_index),
        _ => None,
    }
}

fn stamp(pdf: &crate::pdfium::PdfDocument, page: usize, check: bool, x: f64, y: f64, size: f32) -> Result<usize, String> {
    if check {
        editor::insert_stamp_checkmark(pdf, page, x, y, size)
    } else {
        editor::insert_stamp_cross(pdf, page, x, y, size)
    }
}

/// Applies `a` backwards (undo) or forwards (redo), updating it in place: redo can give
/// re-created objects a new index.
fn apply(app: &mut App, a: &mut EditAction, forward: bool) -> Result<(), String> {
    let doc = app.doc.as_mut().ok_or("no document")?;
    let pdf = &doc.pdf;
    match a {
        EditAction::RotatePage { page_index, old_rotation, new_rotation } => {
            let page = pdf.load_page(*page_index)?;
            page.set_rotation(if forward { *new_rotation } else { *old_rotation });
        }
        EditAction::InsertTextRun { page_index, object_index, text, page_x, page_y, font_size } => {
            if forward {
                *object_index = editor::insert_new_text_run(pdf, *page_index, text, *page_x, *page_y, *font_size)?;
            } else {
                editor::remove_page_object(pdf, *page_index, *object_index)?;
            }
        }
        EditAction::InsertStamp { page_index, object_index, checkmark, page_x, page_y, size_pt } => {
            if forward {
                *object_index = stamp(pdf, *page_index, *checkmark, *page_x, *page_y, *size_pt)?;
            } else {
                editor::remove_page_object(pdf, *page_index, *object_index)?;
            }
        }
        EditAction::InsertImage { page_index, object_index, width_px, height_px, bgra_pixels, page_x, page_y, width_pt, height_pt } => {
            if forward {
                *object_index = editor::insert_image_object(pdf, *page_index, *width_px, *height_px, bgra_pixels.clone(), *page_x, *page_y, *width_pt, *height_pt)?;
            } else {
                editor::remove_page_object(pdf, *page_index, *object_index)?;
            }
        }
        EditAction::HighlightAnnot { page_index, annot_index, rects, color } => {
            if forward {
                *annot_index = editor::add_highlight_annot(pdf, *page_index, rects, *color)?;
            } else {
                editor::remove_annot(pdf, *page_index, *annot_index)?;
            }
        }
        EditAction::InsertBlankPage { page_index, width_pt, height_pt } => {
            if forward {
                pdf.new_page(*page_index, *width_pt, *height_pt)?;
            } else if !pdf.delete_page(*page_index) {
                return Err("couldn't remove the page".into());
            }
        }
        EditAction::MovePage { from, to } => {
            if forward { pdf.move_page(*from, *to)? } else { pdf.move_page(*to, *from)? }
        }
        EditAction::DocumentSnapshot { before_bytes, after_bytes, .. } => {
            // Form entries typed since aren't in either snapshot. Put them in the one that is left
            // behind, so that going the other way brings them back.
            if doc.form_unrecorded {
                *(if forward { &mut *before_bytes } else { &mut *after_bytes }) = pdf.save_to_bytes()?;
            }
            let bytes = if forward { after_bytes.clone() } else { before_bytes.clone() };
            replace_content(app, bytes)?;
        }
    }
    Ok(())
}

/// Swaps the open document's content for `bytes`, saved earlier from the same document.
fn replace_content(app: &mut App, bytes: Vec<u8>) -> Result<(), String> {
    let doc = app.doc.as_mut().ok_or("no document")?;
    let new_pdf = app.pdfium.open_document_from_bytes(bytes, doc.password.as_deref())?;
    app.sel_text = None;
    doc.pages.clear(doc.form.as_ref());
    doc.form = None; // closes before its document does
    doc.form = new_pdf.init_form_env();
    doc.outline = new_pdf.outline();
    doc.pdf = new_pdf;
    doc.form_focus = None;
    doc.form_seen = 0;
    doc.form_unrecorded = false;
    Ok(())
}

fn after_apply(app: &mut App, a: &EditAction, forward: bool) {
    match (action_page(a), a) {
        (Some(p), _) => app.page_changed(p),
        (None, EditAction::DocumentSnapshot { active_page_before, active_page_after, .. }) => {
            app.structure_changed();
            app.go_to_page(if forward { *active_page_after } else { *active_page_before });
        }
        (None, EditAction::MovePage { from, to }) => {
            app.structure_changed();
            app.go_to_page(if forward { *to } else { *from });
        }
        (None, EditAction::InsertBlankPage { page_index, .. }) => {
            app.structure_changed();
            app.go_to_page((*page_index).min(app.page_count().saturating_sub(1)));
        }
        _ => app.structure_changed(),
    }
}

pub fn undo(app: &mut App) {
    step_history(app, false);
}

pub fn redo(app: &mut App) {
    step_history(app, true);
}

fn step_history(app: &mut App, forward: bool) {
    commit_editor(app);
    // With an image still being placed, undo cancels the placement instead of the last edit.
    if app.gizmo.take().is_some() {
        app.invalidate();
        return;
    }
    app.blur_form();
    let Some(doc) = app.doc.as_mut() else { return };
    let taken = if forward { doc.history.take_redo() } else { doc.history.take_undo() };
    let Some(mut entry) = taken else { return };
    let loses_typing = doc.form_unrecorded && matches!(entry.action, EditAction::DocumentSnapshot { .. });
    let result = apply(app, &mut entry.action, forward);
    if result.is_ok() {
        after_apply(app, &entry.action, forward);
    }
    let Some(doc) = app.doc.as_mut() else { return };
    match result {
        Ok(()) => {
            if forward { doc.history.finish_redo(entry) } else { doc.history.finish_undo(entry) }
            if loses_typing {
                app.toast(format!("What you typed in the form since then is undone too. {} brings it back.", if forward { "Undo" } else { "Redo" }), ToastKind::Info);
            }
        }
        Err(e) => {
            doc.history.cancel(entry);
            app.toast(format!("Couldn't {}: {e}", if forward { "redo" } else { "undo" }), ToastKind::Error);
        }
    }
    app.update_title();
    app.invalidate();
}

// ---------------------------------------------------------------------------
// Page operations
// ---------------------------------------------------------------------------

pub fn rotate(app: &mut App, page: usize, quarter_turns: i32) {
    commit_gizmo(app);
    let Some(doc) = &app.doc else { return };
    let Ok(p) = doc.pdf.load_page(page) else { return };
    let old = p.rotation();
    let new = (old + quarter_turns).rem_euclid(4);
    p.set_rotation(new);
    drop(p);
    record(app, EditAction::RotatePage { page_index: page, old_rotation: old, new_rotation: new });
    app.structure_changed();
}

pub fn insert_blank(app: &mut App, at: usize) {
    commit_gizmo(app);
    let Some(doc) = &app.doc else { return };
    let count = doc.page_count();
    let at = at.min(count);
    let (w, h) = doc.pdf.page_size(at.min(count.saturating_sub(1))).map(|(w, h)| (w as f64, h as f64)).unwrap_or((612.0, 792.0));
    if doc.pdf.new_page(at, w, h).is_err() {
        app.toast("Couldn't insert a page", ToastKind::Error);
        return;
    }
    record(app, EditAction::InsertBlankPage { page_index: at, width_pt: w, height_pt: h });
    app.structure_changed();
    app.go_to_page(at);
}

pub fn delete_page(app: &mut App, page: usize) {
    commit_gizmo(app);
    let count = app.page_count();
    if count <= 1 {
        return;
    }
    let msg = format!("Delete page {} of {}?\n\nYou can undo this with Ctrl+Z.", page + 1, count);
    if message_box(app.hwnd, "Delete page", &msg, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
        return;
    }
    let after = page.min(count - 2);
    if snapshot_edit(app, page, after, |pdf, _, _| if pdf.delete_page(page) { Ok(None) } else { Err("the page can't be deleted".into()) }) {
        app.structure_changed();
        app.go_to_page(after);
    }
}

/// Moves a page so that it ends up at index `to`.
pub fn move_page(app: &mut App, from: usize, to: usize) {
    commit_gizmo(app);
    app.blur_form();
    let Some(doc) = &app.doc else { return };
    if from == to || from.max(to) >= doc.page_count() {
        return;
    }
    if let Err(e) = doc.pdf.move_page(from, to) {
        app.toast(format!("Couldn't move the page: {e}"), ToastKind::Error);
        return;
    }
    record(app, EditAction::MovePage { from, to });
    app.structure_changed();
    app.go_to_page(to);
}

/// Asks for a PDF and inserts all of its pages before page `at`.
pub fn prompt_insert_pdf(app: &mut App, at: usize) {
    if let Some(path) = file_dialog(app.hwnd, false, "Insert pages from a PDF", PDF_FILTER, None, None) {
        insert_from(app, &path, at, None);
    }
}

/// Returns false while it is waiting for the right password.
fn insert_from(app: &mut App, path: &Path, at: usize, password: Option<&str>) -> bool {
    let source = match app.pdfium.open_document(path, password) {
        Ok(d) => d,
        Err(e) if e.contains(crate::pdfium::ERR_PASSWORD) => {
            show_prompt(app, PromptKind::InsertPassword { path: path.to_path_buf(), at }, if password.is_some() { WRONG_PASSWORD } else { "" });
            return false;
        }
        Err(e) => {
            message_box(app.hwnd, "zPDF", &format!("Couldn't read \"{}\".\n\n{e}", path.display()), MB_ICONERROR);
            return true;
        }
    };
    commit_gizmo(app);
    let at = at.min(app.page_count());
    let pages: Vec<usize> = (0..source.page_count()).collect();
    if snapshot_edit(app, app.current_page(), at, |pdf, _, _| pdf.import_pages(&source, &pages, at).map(|()| None)) {
        app.structure_changed();
        app.go_to_page(at);
        app.toast(format!("Inserted {} page{}", pages.len(), if pages.len() == 1 { "" } else { "s" }), ToastKind::Success);
    }
    true
}

/// Asks which pages to save as a new PDF.
pub fn prompt_extract(app: &mut App) {
    commit_gizmo(app);
    app.blur_form();
    show_prompt(app, PromptKind::ExtractPages, "");
}

fn extract_to_file(app: &mut App, pages: &[usize]) {
    let Some(doc) = &app.doc else { return };
    if doc.password.is_some() {
        let msg = "This document is password protected, but the new file won't be. Anyone who gets it can open it.\n\nContinue?";
        if message_box(app.hwnd, "zPDF", msg, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
            return;
        }
    }
    let original = doc.path.clone().unwrap_or_else(|| doc.name().into());
    let stem = original.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let Some(target) = ask_save_path(app, &original.with_file_name(format!("{stem} (pages).pdf"))) else { return };
    let Some(doc) = &app.doc else { return };
    // Writing the extract over the open document would throw the other pages away.
    if doc.path.as_deref().is_some_and(|p| same_file(p, &target)) {
        message_box(app.hwnd, "zPDF", "That is the document you have open. Choose another name for the new file.", MB_ICONWARNING);
        return;
    }
    let result = app.pdfium.create_empty_document().and_then(|new| {
        new.import_pages(&doc.pdf, pages, 0)?;
        new.save_to_file(&target)
    });
    match result {
        Ok(()) => app.toast(format!("Saved {} page{} as \"{}\"", pages.len(), if pages.len() == 1 { "" } else { "s" }, target.file_name().unwrap_or_default().to_string_lossy()), ToastKind::Success),
        Err(e) => {
            message_box(app.hwnd, "zPDF", &format!("Couldn't save \"{}\".\n\n{e}", target.display()), MB_ICONERROR);
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
    }
}

/// The document as it was just before a `snapshot_edit`.
struct Snapshot<'a> {
    bytes: &'a [u8],
    /// Opens bytes saved from the same document.
    open: &'a dyn Fn(Vec<u8>) -> Result<PdfDocument, String>,
}

/// Runs an edit that the engine can't invert precisely, recording before/after document bytes.
/// `f` edits the document in place, or returns the bytes of a new version to replace it.
/// If the edit fails halfway, the document goes back to how it was.
fn snapshot_edit(
    app: &mut App,
    page_before: usize,
    page_after: usize,
    f: impl FnOnce(&PdfDocument, Option<&PdfFormEnv>, &Snapshot) -> Result<Option<Vec<u8>>, String>,
) -> bool {
    app.blur_form();
    app.sel_text = None;
    let Some(doc) = &mut app.doc else { return false };
    doc.pages.clear(doc.form.as_ref());
    set_cursor(IDC_WAIT); // long documents take a few seconds; the next mouse move resets it
    let before = match doc.pdf.save_to_bytes() {
        Ok(b) => b,
        Err(e) => {
            app.toast(e, ToastKind::Error);
            return false;
        }
    };
    let (pdfium, password) = (&app.pdfium, doc.password.as_deref());
    let open = |b| pdfium.open_document_from_bytes(b, password);
    let edited = f(&doc.pdf, doc.form.as_ref(), &Snapshot { bytes: &before, open: &open });
    let result = match edited {
        Ok(Some(bytes)) => replace_content(app, bytes.clone()).map(|()| bytes),
        Ok(None) => doc.pdf.save_to_bytes().inspect(|_| {
            doc.sync_form();
            doc.form_unrecorded = false;
        }),
        Err(e) => Err(e),
    };
    match result {
        Ok(after) => {
            record(app, EditAction::DocumentSnapshot { before_bytes: before, after_bytes: after, active_page_before: page_before, active_page_after: page_after });
            true
        }
        Err(e) => {
            // The form entries typed so far are in `before`, so nothing is lost.
            let restored = replace_content(app, before);
            app.structure_changed();
            app.toast(if restored.is_ok() { format!("Nothing was changed: {e}") } else { e }, ToastKind::Error);
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Content edits
// ---------------------------------------------------------------------------

/// Adds an object to a page with `add`, which returns its index. If the page can't take it, the
/// document stays as it was.
fn add_object(app: &mut App, page: usize, add: impl FnOnce(&PdfDocument) -> Result<usize, String>) -> Result<usize, String> {
    let doc = app.doc.as_ref().ok_or("no document")?;
    if !editor::has_groups(&doc.pdf.load_page(page)?) {
        return add(&doc.pdf);
    }
    app.blur_form(); // what was typed into a form field must be in the copy
    let doc = app.doc.as_ref().ok_or("no document")?;
    let before = doc.pdf.save_to_bytes()?;
    let added = editor::adds_safely(&doc.pdf, page, add);
    if added.is_err() {
        replace_content(app, before)?;
        app.structure_changed();
    }
    added
}

pub fn place_stamp(app: &mut App, page: usize, x: f64, y: f64, check: bool) {
    let size = 28.0;
    match add_object(app, page, |pdf| stamp(pdf, page, check, x, y, size)) {
        Ok(idx) => {
            record(app, EditAction::InsertStamp { page_index: page, object_index: idx, checkmark: check, page_x: x, page_y: y, size_pt: size });
            app.page_changed(page);
        }
        Err(e) => app.toast(format!("Couldn't add stamp: {e}"), ToastKind::Error),
    }
}

/// Highlights the current text selection, one annotation per page.
pub fn highlight_selection(app: &mut App) {
    let rects = std::mem::take(&mut app.selection.rects);
    app.selection.text.clear();
    let mut pages: Vec<usize> = rects.iter().map(|(p, _)| *p).collect();
    pages.dedup();
    for page in pages {
        let page_rects: Vec<RectF> = rects.iter().filter(|(p, _)| *p == page).map(|(_, r)| *r).collect();
        let Some(doc) = &app.doc else { return };
        match editor::add_highlight_annot(&doc.pdf, page, &page_rects, editor::HIGHLIGHT_COLOR) {
            Ok(idx) => {
                record(app, EditAction::HighlightAnnot { page_index: page, annot_index: idx, rects: page_rects, color: editor::HIGHLIGHT_COLOR });
                app.page_changed(page);
            }
            Err(e) => app.toast(format!("Couldn't highlight: {e}"), ToastKind::Error),
        }
    }
    app.invalidate();
}

pub fn redact(app: &mut App, page: usize, rect: RectF) {
    let blackline = !app.redact_clear;
    let (mut also_on, mut as_picture) = (Vec::new(), false);
    let ok = snapshot_edit(app, page, page, |pdf, form, before| {
        let r = editor::redact(pdf, form, before.bytes, before.open, page, rect, blackline)?;
        (also_on, as_picture) = (r.also_on, r.as_picture);
        Ok(Some(r.bytes))
    });
    if !ok {
        return;
    }
    // Fields on other pages can share a redacted value, so every page is drawn anew.
    app.structure_changed();
    let message = if !also_on.is_empty() {
        let pages: Vec<String> = also_on.iter().take(5).map(|p| (p + 1).to_string()).collect();
        let more = if also_on.len() > 5 { " and more" } else { "" };
        format!("Redacted here, but part of it is also on page {}{more}. Redact it there too.", pages.join(", "))
    } else if as_picture {
        "Redacted. This page is now a picture, so its text can't be selected or edited.".to_string()
    } else {
        "Redacted. Permanent once you save.".to_string()
    };
    app.toast(message, ToastKind::Info);
}

pub fn copy_selection(app: &mut App) {
    if app.selection.text.is_empty() {
        return;
    }
    if crate::wic_decoder::set_clipboard_text(&app.selection.text) {
        app.toast("Copied", ToastKind::Success);
    }
}

// ---------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------

pub fn start_image(app: &mut App, w: u32, h: u32, pixels: Vec<u8>) {
    commit_gizmo(app); // an image still being positioned stays where it is
    let page = app.current_page();
    let Some(l) = app.layouts.get(page) else { return };
    let (lw, lh) = (l.w_pt, l.h_pt);
    // Sized as it will look on screen first; layout sizes already include /Rotate.
    let aspect = w as f64 / h.max(1) as f64;
    let mut gw = (lw * 0.4).min(w as f64 * 0.75);
    let mut gh = gw / aspect;
    if gh > lh * 0.4 {
        gh = lh * 0.4;
        gw = gh * aspect;
    }
    // The gizmo itself lives in unrotated PDF space, where a sideways page swaps the axes.
    let rot = app.doc.as_mut().and_then(|d| d.page(page)).map_or(0, |p| p.rotation());
    let (pw, ph) = if rot % 2 == 1 { (lh, lw) } else { (lw, lh) };
    if rot % 2 == 1 {
        std::mem::swap(&mut gw, &mut gh);
    }
    app.gizmo = Some(ImageGizmo { page, x: (pw - gw) / 2.0, y: (ph - gh) / 2.0, w: gw, h: gh, px_w: w, px_h: h, pixels });
    app.toast("Drag to position · Enter to place · Esc to cancel", ToastKind::Info);
}

pub fn prompt_insert_image(app: &mut App) {
    let filter = "Images (*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.tif;*.tiff)\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.tif;*.tiff\0All files (*.*)\0*.*\0";
    let Some(path) = file_dialog(app.hwnd, false, "Insert image", filter, None, None) else { return };
    match crate::wic_decoder::decode_image_to_bgra(&path) {
        Ok((w, h, px)) => start_image(app, w, h, px),
        Err(e) => app.toast(format!("Couldn't read image: {e}"), ToastKind::Error),
    }
}

pub fn paste_image(app: &mut App) {
    match crate::wic_decoder::get_clipboard_image_bgra() {
        Some((w, h, px)) => start_image(app, w, h, px),
        None => app.toast("The clipboard has no image", ToastKind::Info),
    }
}

pub fn commit_gizmo(app: &mut App) {
    let Some(g) = app.gizmo.take() else { return };
    match add_object(app, g.page, |pdf| editor::insert_image_object(pdf, g.page, g.px_w, g.px_h, g.pixels.clone(), g.x, g.y, g.w, g.h)) {
        Ok(idx) => {
            record(app, EditAction::InsertImage {
                page_index: g.page,
                object_index: idx,
                width_px: g.px_w,
                height_px: g.px_h,
                bgra_pixels: g.pixels,
                page_x: g.x,
                page_y: g.y,
                width_pt: g.w,
                height_pt: g.h,
            });
            app.page_changed(g.page);
        }
        Err(e) => app.toast(format!("Couldn't insert image: {e}"), ToastKind::Error),
    }
}

// ---------------------------------------------------------------------------
// In-place text editor
// ---------------------------------------------------------------------------

static mut OLD_EDIT_PROC: isize = 0;

unsafe extern "system" fn editor_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let app = super::app_ptr();
    if !app.is_null() {
        let app = &mut *app;
        match msg {
            WM_KEYDOWN => match wparam as i32 {
                VK_RETURN => {
                    commit_editor(app);
                    return 0;
                }
                VK_ESCAPE => {
                    cancel_editor(app);
                    return 0;
                }
                // Let the EDIT control handle its own clipboard / select-all / undo.
                0x41 | 0x43 | 0x56 | 0x58 if key_down(VK_CONTROL) => {}
                0x5A if key_down(VK_CONTROL) && !key_down(VK_SHIFT) && SendMessageW(hwnd, EM_CANUNDO, 0, 0) != 0 => {}
                // Only real app shortcuts leave the editor. Ctrl on its own, Ctrl+arrows,
                // Ctrl+Backspace/Delete/Home/End and AltGr (Ctrl+Alt) characters stay in the EDIT.
                vk if key_down(VK_CONTROL)
                    && !key_down(VK_MENU)
                    && (matches!(vk, 0x30..=0x39 | 0x41..=0x5A) || matches!(vk, VK_OEM_PLUS | VK_OEM_MINUS | VK_ADD | VK_SUBTRACT)) =>
                {
                    commit_editor(app);
                    super::commands::shortcut(app, vk);
                    return 0;
                }
                _ => {}
            },
            WM_CHAR if wparam == 0x0D || wparam == 0x1B || (wparam < 0x20 && key_down(VK_CONTROL) && !matches!(wparam, 0x01 | 0x03 | 0x16 | 0x18 | 0x1A)) => return 0,
            _ => {}
        }
    }
    CallWindowProcW(OLD_EDIT_PROC, hwnd, msg, wparam, lparam)
}

/// Moves a text run by (dx, dy) PDF points (a drag with the Edit tool).
pub fn move_text(app: &mut App, page: usize, object: usize, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    let mut disturbed = false;
    let moved = snapshot_edit(app, page, page, |pdf, _, _| {
        disturbed = editor::move_page_object(pdf, page, object, dx, dy)?;
        Ok(None)
    });
    if moved {
        app.page_changed(page);
        if disturbed {
            keep_disturbed(app);
        }
    }
}

/// Asks about an edit that is on the page already but changed how the rest of it looks. Takes the
/// edit back, and returns false, if the user doesn't want it.
fn keep_disturbed(app: &mut App) -> bool {
    app.invalidate();
    unsafe { UpdateWindow(app.hwnd) }; // the question is about what can be seen behind it
    let question = "This edit also changed how other parts of the page look, such as spacing or colours. zPDF can't edit this page without that.\n\nKeep the edit?";
    let keep = message_box(app.hwnd, "zPDF", question, MB_YESNO | MB_ICONWARNING) == IDYES;
    if !keep {
        undo(app);
    }
    keep
}

/// Opens the in-place editor over the text run at (x, y), or a new run if there is none.
pub fn begin_text_edit(app: &mut App, x: i32, y: i32) {
    commit_editor(app);
    let Some(page_idx) = app.page_at(x, y) else { return };
    let Some((px, py)) = app.to_pdf(page_idx, x, y) else { return };
    let scale = app.layouts[page_idx].w as f64 / app.layouts[page_idx].w_pt.max(1.0);
    let hit = {
        let Some(page) = app.doc.as_mut().and_then(|d| d.page(page_idx)) else { return };
        editor::hit_test_text_object(page, px as f32, py as f32, 4.0).map(|(idx, text, bounds)| {
            // The size on the page: many PDFs set the font at size 1 and scale it up.
            let size = page.get_object(idx).and_then(|o| {
                let scale = o.get_matrix().map_or(1.0, |m| m[2].hypot(m[3]));
                Some(o.get_font_size()? * scale)
            });
            let size = size.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(12.0);
            (idx, text, bounds, size)
        })
    };
    let (object, text, rect, size) = match hit {
        Some((idx, text, bounds, size)) => {
            let r = app.rect_to_screen(page_idx, bounds).unwrap_or(RECT::xywh(x, y, 160, 24));
            (Some(idx), text, r, size)
        }
        None => {
            let size = 12.0f32;
            let h = (size as f64 * scale * 1.3) as i32;
            (None, String::new(), RECT::xywh(x, y - h / 2, app.s(200), h), size)
        }
    };
    let font_px = ((size as f64 * scale).round() as i32).max(app.s(11));
    let pad = app.s(4);
    let er = RECT::new(rect.left - pad, rect.top - pad, rect.right.max(rect.left + app.s(120)) + pad * 4, rect.bottom.max(rect.top + font_px) + pad);
    unsafe {
        let class = wide("EDIT");
        let tw = wide(&text);
        let h = CreateWindowExW(0, class.as_ptr(), tw.as_ptr(), WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL, er.left, er.top, er.width(), er.height(), app.hwnd, ID_EDITOR as HMENU, GetModuleHandleW(ptr::null()), ptr::null_mut());
        if h.is_null() {
            return;
        }
        let face = wide("Segoe UI");
        let font = CreateFontW(-font_px, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
        SendMessageW(h, WM_SETFONT, font as WPARAM, 1);
        OLD_EDIT_PROC = SetWindowLongPtrW(h, GWLP_WNDPROC, editor_proc as *const () as isize);
        app.editor = Some(TextEditor { hwnd: h, font, page: page_idx, object, original: text, at: (px, py), size, rect: er });
        fit_editor(app);
        SendMessageW(h, EM_SETSEL, 0, -1);
        SetFocus(h);
    }
    app.hover_text = None;
    app.invalidate();
}

/// Widens the in-place editor so that its text fits, up to the edge of the view.
pub fn fit_editor(app: &mut App) {
    let right = app.view_rect().right;
    let Some(ed) = &mut app.editor else { return };
    let text: Vec<u16> = window_text(ed.hwnd).encode_utf16().collect();
    let mut size = SIZE::default();
    unsafe {
        let dc = GetDC(ed.hwnd);
        let old = SelectObject(dc, ed.font);
        GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
        SelectObject(dc, old);
        ReleaseDC(ed.hwnd, dc);
    }
    // Room for the caret and the next letter.
    let want = (ed.rect.left + size.cx + ed.rect.height()).min(right);
    if want > ed.rect.right {
        ed.rect.right = want;
        let (mut from, mut to) = (0u32, 0u32);
        unsafe {
            MoveWindow(ed.hwnd, ed.rect.left, ed.rect.top, ed.rect.width(), ed.rect.height(), 1);
            // It has already scrolled to show the last letter: bring the first ones back.
            SendMessageW(ed.hwnd, EM_GETSEL, &mut from as *mut u32 as WPARAM, &mut to as *mut u32 as LPARAM);
            for (a, b) in [(0, 0), (from, to)] {
                SendMessageW(ed.hwnd, EM_SETSEL, a as WPARAM, b as LPARAM);
                SendMessageW(ed.hwnd, EM_SCROLLCARET, 0, 0);
            }
        }
        app.invalidate();
    }
}

fn close_editor_window(ed: &TextEditor, hwnd: HWND) {
    unsafe {
        DestroyWindow(ed.hwnd);
        DeleteObject(ed.font);
        SetFocus(hwnd);
    }
}

pub fn cancel_editor(app: &mut App) {
    if let Some(ed) = app.editor.take() {
        close_editor_window(&ed, app.hwnd);
        app.invalidate();
    }
}

pub fn commit_editor(app: &mut App) {
    // Take it out first: destroying the EDIT sends EN_KILLFOCUS, which calls back in here.
    let Some(ed) = app.editor.take() else { return };
    let text = window_text(ed.hwnd);
    close_editor_window(&ed, app.hwnd);
    match ed.object {
        Some(idx) if text != ed.original => {
            let mut edit = TextEdit::default();
            let ok = snapshot_edit(app, ed.page, ed.page, |pdf, _, _| {
                edit = editor::edit_text_run(pdf, ed.page, idx, &ed.original, &text)?;
                Ok(None)
            });
            if ok {
                app.page_changed(ed.page);
                if edit.disturbed && !keep_disturbed(app) {
                    return;
                }
                if edit.similar_font {
                    app.toast("The original font doesn't have all of these letters, so this text now uses a similar one", ToastKind::Info);
                }
            }
        }
        None if !text.trim().is_empty() => {
            match add_object(app, ed.page, |pdf| editor::insert_new_text_run(pdf, ed.page, &text, ed.at.0, ed.at.1, ed.size)) {
                Ok(idx) => {
                    record(app, EditAction::InsertTextRun { page_index: ed.page, object_index: idx, text, page_x: ed.at.0, page_y: ed.at.1, font_size: ed.size });
                    app.page_changed(ed.page);
                }
                Err(e) => app.toast(format!("Couldn't add text: {e}"), ToastKind::Error),
            }
        }
        _ => app.invalidate(),
    }
}
