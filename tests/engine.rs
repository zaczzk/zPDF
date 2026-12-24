// End-to-end tests of the zPDF engine (PDFium wrappers + editor) against a real pdfium.dll.
//
// Skips (prints and passes) when pdfium.dll is not found next to the test
// executable or in CARGO_MANIFEST_DIR, unless ZPDF_REQUIRE_PDFIUM=1 (set in CI, so the engine can
// never go untested there). Everything runs inside one #[test]
// because PDFium is not thread-safe and the test harness runs tests in parallel.

use std::path::{Path, PathBuf};

use zpdf::editor::{
    add_highlight_annot, edit_text_run, hit_test_text_object, insert_image_object,
    insert_new_text_run, redact, remove_annot, EditAction, Redaction, TextEdit, UndoManager, HIGHLIGHT_COLOR,
};
use zpdf::pdfium::{PdfDocument, PdfFormEnv, PdfPage, PdfiumLibrary, RectF, FPDF_PAGEOBJ_IMAGE, FPDF_FILLMODE_WINDING};

const TITLE: &str = "zPDF Document Editor";
const SECOND: &str = "Second line of text";
const IMG_PX: u32 = 192;
const IMG_X: f64 = 300.0;
const IMG_Y: f64 = 300.0;
const IMG_PT: f64 = 200.0;

fn find_pdfium() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let candidates = [
        exe_dir.join("pdfium.dll"),
        exe_dir.parent().map(|p| p.join("pdfium.dll")).unwrap_or_default(),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("pdfium.dll"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zpdf_engine_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Deterministic, incompressible pixel data (xorshift), fully opaque.
fn noise_pixels() -> Vec<u8> {
    let mut s: u32 = 0x9E37_79B9;
    let mut px = Vec::with_capacity((IMG_PX * IMG_PX * 4) as usize);
    for _ in 0..IMG_PX * IMG_PX {
        for _ in 0..3 {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            px.push((s >> 24) as u8);
        }
        px.push(0xFF);
    }
    px
}

/// Two-page letter document: page 0 has two text runs and a noise image,
/// page 1 is blank.
fn build_sample(lib: &PdfiumLibrary) -> PdfDocument {
    let doc = lib.create_empty_document().expect("create doc");
    doc.new_page(0, 612.0, 792.0).expect("page 0");
    doc.new_page(1, 612.0, 792.0).expect("page 1");
    insert_new_text_run(&doc, 0, TITLE, 54.0, 720.0, 28.0).expect("title");
    insert_new_text_run(&doc, 0, SECOND, 54.0, 680.0, 14.0).expect("second line");
    insert_image_object(&doc, 0, IMG_PX, IMG_PX, noise_pixels(), IMG_X, IMG_Y, IMG_PT, IMG_PT).expect("image");
    doc
}

fn page_has_text(doc: &PdfDocument, page: usize, needle: &str) -> bool {
    let page = doc.load_page(page).expect("load page");
    !page.load_text_page().expect("text page").search(needle, true).is_empty()
}

/// Renders at 1px per point (rotate = 0) and returns (buffer, width, height).
fn render(page: &PdfPage) -> (Vec<u8>, i32, i32) {
    let (w, h) = page.dimensions();
    let (w, h) = (w.round() as i32, h.round() as i32);
    let mut buf = vec![0u8; (w * h * 4) as usize];
    page.render_region(&mut buf, w, h, w * 4, 0, 0, w, h, None).expect("render");
    (buf, w, h)
}

/// BGRA pixel at PDF page coordinates (unrotated page, 1px per point).
fn pixel_at(buf: &[u8], w: i32, h: i32, x: i32, y_pdf: i32) -> [u8; 4] {
    let y = h - 1 - y_pdf;
    let i = ((y * w + x) * 4) as usize;
    buf[i..i + 4].try_into().unwrap()
}

#[test]
fn engine_end_to_end() {
    let Some(dll) = find_pdfium() else {
        assert_ne!(std::env::var("ZPDF_REQUIRE_PDFIUM").as_deref(), Ok("1"), "pdfium.dll is required here but was not found");
        println!("SKIPPED: pdfium.dll not found next to the test exe or in CARGO_MANIFEST_DIR");
        return;
    };
    let lib = PdfiumLibrary::load(&dll).expect("load pdfium.dll");
    let dir = temp_dir();

    rotation_semantics(&lib);
    open_save_in_place(&lib, &dir);
    highlight_annotations(&lib);
    redaction_overwrites_image_data(&lib, &dir);
    redaction_partial_image_text_and_annots(&lib, &dir);
    navigation_and_passwords(&lib);
    undo_redo_saved_point(&lib);
    encrypted_snapshots_reopen(&lib);
    form_typing_and_clipboard(&lib);
    redaction_leaves_nothing_readable(&lib);
    redaction_keeps_everything_else(&lib);
    edits_never_damage_the_page(&lib);
    form_redaction_leaves_no_value(&lib);
    text_edits_stay_visible(&lib);
    typed_text_is_never_garbled(&lib);
    new_content_is_upright_on_rotated_pages(&lib);
    moving_and_copying_pages(&lib);
    printing_has_no_screen_effects(&lib);
    saving_keeps_the_existing_file_identity(&lib, &dir);

    let _ = std::fs::remove_dir_all(&dir);
}

/// Documents how PDFium treats /Rotate: sizes already include it, and
/// rendering with rotate = 0 already applies it.
fn rotation_semantics(lib: &PdfiumLibrary) {
    let doc = lib.create_empty_document().expect("doc");
    let page = doc.new_page(0, 612.0, 792.0).expect("page");
    // Black square in the unrotated page's top-left corner.
    let path = doc.create_path(0.0, 692.0).expect("path");
    path.path_line_to(100.0, 692.0);
    path.path_line_to(100.0, 792.0);
    path.path_line_to(0.0, 792.0);
    path.path_close();
    path.path_set_draw_mode(FPDF_FILLMODE_WINDING, false);
    path.set_fill_color(0, 0, 0, 255);
    page.insert_object(&path);
    assert!(page.generate_content());
    page.set_rotation(1);
    drop(page);

    let page = doc.load_page(0).expect("reload");
    let (w, h) = page.dimensions();
    let size = doc.page_size(0).expect("page_size");
    println!("rotation=1: dimensions={:?} page_size={:?} (unrotated 612x792)", (w, h), size);
    assert_eq!((w.round(), h.round()), (792.0, 612.0), "FPDF_GetPageWidthF/HeightF include /Rotate");
    assert_eq!((size.0.round(), size.1.round()), (792.0, 612.0), "FPDF_GetPageSizeByIndexF includes /Rotate");

    // Rendered with rotate=0 into the rotated (792x612) frame, a 90° clockwise
    // turn moves the top-left square to the top-right corner.
    let (bw, bh) = (792, 612);
    let mut buf = vec![0u8; bw * bh * 4];
    page.render_into_buffer(&mut buf, bw as i32, bh as i32, (bw * 4) as i32, 0, 0).expect("render");
    let px = |x: usize, y: usize| buf[(y * bw + x) * 4];
    println!("rotate=0 render: top-left={} top-right={}", px(50, 50), px(bw - 50, 50));
    assert!(px(bw - 50, 50) < 40 && px(50, 50) > 200, "FPDF_RenderPageBitmap(rotate=0) applies the page's /Rotate");

    // Passing the page's own rotation again stacks on top of /Rotate (here
    // 90° + 90° = 180°): the square lands bottom-right of an upright frame.
    let (bw, bh) = (612, 792);
    let mut buf = vec![0u8; bw * bh * 4];
    page.render_into_buffer(&mut buf, bw as i32, bh as i32, (bw * 4) as i32, page.rotation(), 0).expect("render");
    let px = |x: usize, y: usize| buf[(y * bw + x) * 4];
    assert!(px(bw - 50, bh - 50) < 40 && px(50, 50) > 200, "rotate argument is added to /Rotate");
}

fn open_save_in_place(lib: &PdfiumLibrary, dir: &Path) {
    let path = dir.join("sample.pdf");
    build_sample(lib).save_to_file(&path).expect("save sample");

    let doc = lib.open_document(&path, None).expect("open from file");
    assert_eq!(doc.page_count(), 2);
    assert_eq!(doc.page_size(0), Some((612.0, 792.0)));
    assert!(page_has_text(&doc, 0, TITLE));

    // Text hit-test + mutation.
    let page = doc.load_page(0).expect("page 0");
    let (obj_idx, text, bounds) = hit_test_text_object(&page, 60.0, 725.0, 10.0).expect("hit title");
    assert!(text.contains(TITLE), "hit-test returned {:?}", text);
    assert!(bounds.contains(60.0, 725.0));
    drop(page);
    edit_text_run(&doc, 0, obj_idx, &text, "Mutated Title").expect("mutate");
    assert!(page_has_text(&doc, 0, "Mutated Title"));

    // Save over the file the document was opened from, keep using the open
    // document, then reopen from disk.
    doc.save_to_file(&path).expect("save in place");
    assert!(page_has_text(&doc, 0, SECOND), "open document still readable after in-place save");
    assert!(!dir.read_dir().unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("zpdf-tmp")));
    drop(doc);
    let reopened = lib.open_document(&path, None).expect("reopen");
    assert_eq!(reopened.page_count(), 2);
    assert!(page_has_text(&reopened, 0, "Mutated Title"));
    assert!(page_has_text(&reopened, 0, SECOND));
}

fn highlight_annotations(lib: &PdfiumLibrary) {
    let doc = build_sample(lib);
    let rects = [
        RectF { left: 100.0, top: 150.0, right: 300.0, bottom: 120.0 },
        RectF { left: 100.0, top: 110.0, right: 250.0, bottom: 80.0 },
    ];
    let idx = add_highlight_annot(&doc, 1, &rects, HIGHLIGHT_COLOR).expect("add highlight");
    let page = doc.load_page(1).expect("page 1");
    assert_eq!(page.annot_count(), 1);
    let (buf, w, h) = render(&page);
    let inside = pixel_at(&buf, w, h, 200, 135);
    let outside = pixel_at(&buf, w, h, 200, 400);
    println!("highlight pixel inside={:?} outside={:?}", inside, outside);
    assert_eq!(outside, [255, 255, 255, 255]);
    // Yellow: blue channel well below red/green.
    assert!(inside[0] < 120 && inside[1] > 150 && inside[2] > 200, "highlight annotation renders");
    drop(page);

    // Persists through save/reload.
    let reloaded = lib.open_document_from_bytes(doc.save_to_bytes().expect("save"), None).expect("reload");
    assert_eq!(reloaded.load_page(1).expect("page").annot_count(), 1);

    remove_annot(&doc, 1, idx).expect("remove highlight");
    let page = doc.load_page(1).expect("page 1");
    assert_eq!(page.annot_count(), 0);
    let (buf, w, h) = render(&page);
    assert_eq!(pixel_at(&buf, w, h, 200, 135), [255, 255, 255, 255], "highlight gone after removal");
}

fn image_rect() -> RectF {
    RectF { left: IMG_X as f32, bottom: IMG_Y as f32, right: (IMG_X + IMG_PT) as f32, top: (IMG_Y + IMG_PT) as f32 }
}

/// Redacting the whole image must remove its (incompressible) pixel data from
/// the saved file, not just hide it.
fn redaction_overwrites_image_data(lib: &PdfiumLibrary, dir: &Path) {
    let path = dir.join("redact_full.pdf");
    build_sample(lib).save_to_file(&path).expect("save");
    let before = std::fs::metadata(&path).unwrap().len();
    let image_bytes = (IMG_PX * IMG_PX * 3) as u64;
    assert!(before > image_bytes, "image data present before redaction ({} bytes)", before);

    let doc = lib.open_document(&path, None).expect("open");
    let (doc, _) = redact_and_reload(lib, &doc, None, 0, image_rect(), true);
    doc.save_to_file(&path).expect("save in place");
    drop(doc);
    let after = std::fs::metadata(&path).unwrap().len();
    println!("redaction: file {} -> {} bytes (image data {} bytes)", before, after, image_bytes);
    assert!(after + image_bytes * 9 / 10 < before, "original image bytes are gone from the saved file");

    let doc = lib.open_document(&path, None).expect("reopen");
    assert!(page_has_text(&doc, 0, SECOND), "text outside the redaction survives");
}

fn redaction_partial_image_text_and_annots(lib: &PdfiumLibrary, dir: &Path) {
    let doc = build_sample(lib);
    // Highlight over the second line, then redact the left half of the image
    // and the second line.
    add_highlight_annot(&doc, 0, &[RectF { left: 54.0, top: 695.0, right: 180.0, bottom: 678.0 }], HIGHLIGHT_COLOR).expect("annot");
    let left_half = RectF { right: (IMG_X + IMG_PT / 2.0) as f32, ..image_rect() };
    let (doc, _) = redact_and_reload(lib, &doc, None, 0, left_half, false);
    let (doc, _) = redact_and_reload(lib, &doc, None, 0, RectF { left: 50.0, top: 700.0, right: 200.0, bottom: 675.0 }, true);

    let path = dir.join("redact_partial.pdf");
    doc.save_to_file(&path).expect("save");
    drop(doc);
    let doc = lib.open_document(&path, None).expect("reopen");
    assert!(!page_has_text(&doc, 0, SECOND), "redacted text is gone");
    assert!(page_has_text(&doc, 0, TITLE), "unrelated text survives");
    let page = doc.load_page(0).expect("page");
    assert_eq!(page.annot_count(), 0, "intersecting annotation removed");

    let img = (0..page.count_objects())
        .filter_map(|i| page.get_object(i))
        .find(|o| o.get_type() == FPDF_PAGEOBJ_IMAGE)
        .expect("image object still present");
    let mut bmp = img.get_image_bitmap().expect("image bitmap");
    let (stride, bpp) = (bmp.stride() as usize, bmp.bytes_per_pixel());
    assert!(bpp >= 3, "decoded format {}", bmp.format());
    let pixels = bmp.pixels_mut();
    let original = noise_pixels();
    let row = 96usize;
    let px = |x: usize| &pixels[row * stride + x * bpp..][..3];
    let orig = |x: usize| &original[(row * IMG_PX as usize + x) * 4..][..3];
    assert_eq!(px(10), &[0, 0, 0], "left half blacked out");
    assert_eq!(px(180), orig(180), "right half untouched");
}

fn undo_redo_saved_point(lib: &PdfiumLibrary) {
    let doc = build_sample(lib);
    let page = doc.load_page(0).expect("page");
    let (obj, old_text, _) = hit_test_text_object(&page, 60.0, 725.0, 10.0).expect("hit");
    drop(page);

    let mut undo = UndoManager::new();
    assert!(undo.is_at_saved_point());
    let before_bytes = doc.save_to_bytes().expect("save");
    edit_text_run(&doc, 0, obj, &old_text, "Edited").expect("edit");
    let after_bytes = doc.save_to_bytes().expect("save");
    undo.push(EditAction::DocumentSnapshot { before_bytes, after_bytes, active_page_before: 0, active_page_after: 0 });
    assert!(!undo.is_at_saved_point());
    undo.mark_saved();

    let open = |b: &Vec<u8>| lib.open_document_from_bytes(b.clone(), None).expect("reopen");
    match undo.undo() {
        Some(EditAction::DocumentSnapshot { before_bytes, .. }) => assert!(page_has_text(&open(before_bytes), 0, TITLE)),
        other => panic!("unexpected undo action {:?}", other),
    }
    assert!(!undo.is_at_saved_point(), "undo past the save is dirty");
    assert!(undo.can_redo());

    match undo.redo() {
        Some(EditAction::DocumentSnapshot { after_bytes, .. }) => assert!(page_has_text(&open(after_bytes), 0, "Edited")),
        other => panic!("unexpected redo action {:?}", other),
    }
    assert!(undo.is_at_saved_point(), "redo back to the save is clean");
}

/// Outline, links, reading-order text ranges and password handling, against hand-written
/// fixtures (PDFium can't author outlines or encryption itself).
fn navigation_and_passwords(lib: &PdfiumLibrary) {
    use zpdf::pdfium::{LinkTarget, ERR_PASSWORD};
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures");

    let doc = lib.open_document(&fixtures.join("links.pdf"), None).expect("open links.pdf");
    let outline = doc.outline();
    let titles: Vec<(&str, usize)> = outline.iter().map(|o| (o.title.as_str(), o.depth)).collect();
    assert_eq!(
        titles,
        [("Chapter 1: Introduction", 0), ("Chapter 2: Middle", 0), ("Chapter 3: End", 0), ("Section 3.1", 1)],
        "outline is flattened depth-first"
    );
    assert_eq!(outline[3].target, Some(LinkTarget::Page { index: 2, y: Some(420.0) }));

    let page = doc.load_page(0).expect("page 1");
    assert_eq!(doc.link_at(&page, 100.0, 645.0), Some(LinkTarget::Page { index: 2, y: Some(420.0) }), "internal link");
    assert_eq!(doc.link_at(&page, 100.0, 605.0), Some(LinkTarget::Uri("https://example.com/".into())), "web link");
    assert_eq!(doc.link_at(&page, 500.0, 100.0), None, "no link in empty space");

    let tp = page.load_text_page().expect("text page");
    let start = tp.get_char_index_at_pos(76.0, 563.0, 5.0, 5.0).expect("char under 'The'");
    assert_eq!(tp.text_range(start, 9), "The quick");
    let rects = tp.range_rects(start, 9);
    assert_eq!(rects.len(), 1, "a single-line range has one rect");
    println!("[nav] outline, links and text ranges OK");

    let locked = fixtures.join("locked.pdf");
    let err = lib.open_document(&locked, None).err().expect("locked.pdf needs a password");
    assert!(err.contains(ERR_PASSWORD), "unexpected error: {err}");
    assert!(lib.open_document(&locked, Some("nope")).is_err(), "wrong password rejected");
    let unlocked = lib.open_document(&locked, Some("test")).expect("right password opens it");
    assert_eq!(unlocked.page_count(), 1);
    println!("[nav] password handling OK");
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

fn page_text(doc: &PdfDocument, page: usize) -> String {
    let page = doc.load_page(page).expect("page");
    let text = page.load_text_page().expect("text page");
    text.text_range(0, text.count_chars())
}

/// Saving keeps the encryption, so undo snapshots of a protected document need its password.
fn encrypted_snapshots_reopen(lib: &PdfiumLibrary) {
    let doc = lib.open_document(&fixture("locked.pdf"), Some("test")).expect("open");
    let bytes = doc.save_to_bytes().expect("save");
    assert!(lib.open_document_from_bytes(bytes.clone(), None).is_err(), "saving must not drop the password");
    assert_eq!(lib.open_document_from_bytes(bytes, Some("test")).expect("reopen").page_count(), 1);
}

fn form_typing_and_clipboard(lib: &PdfiumLibrary) {
    let doc = lib.open_document(&fixture("form.pdf"), None).expect("open");
    let form = doc.init_form_env().expect("form");
    let page = doc.load_page(0).expect("page");
    form.on_after_load_page(&page);
    let click = |x, y| {
        form.on_mouse_move(&page, 0, x, y);
        assert!(form.on_lbutton_down(&page, 0, x, y), "field at {x},{y} takes the click");
        form.on_lbutton_up(&page, 0, x, y);
    };
    let typed = |s: &str| s.chars().for_each(|c| _ = form.on_char(&page, c as i32, 0));

    click(140.0, 550.0);
    typed("one\rtwo");
    form.select_all(&page);
    let copied = form.selected_text(&page);
    assert_eq!(copied.split(['\r', '\n']).filter(|l| !l.is_empty()).collect::<Vec<_>>(), ["one", "two"], "Enter starts a new line");

    click(140.0, 686.0);
    form.replace_selection(&page, "pasted");
    form.select_all(&page);
    assert_eq!(form.selected_text(&page), "pasted");
    // The recovery copy includes what is still being typed.
    let (field, text) = form.focused_text(&page).expect("text that isn't stored yet");
    assert_eq!(text, "pasted");
    let copy = lib.open_document_from_bytes(doc.save_to_bytes().expect("save"), None).expect("copy");
    assert!(find(&readable(&copy.save_to_bytes().expect("save")), b"pasted").is_none());
    let copy_form = copy.init_form_env().expect("form");
    copy_form.fill_field(&copy.load_page(0).expect("page"), field, &text);
    assert!(find(&readable(&copy.save_to_bytes().expect("save")), b"pasted").is_some());
    assert_eq!(form.focused_text(&page).map(|t| t.1).as_deref(), Some("pasted"), "typing goes on undisturbed");
    form.replace_selection(&page, "");
    form.select_all(&page);
    assert_eq!(form.selected_text(&page), "", "cut empties the field");
    form.kill_focus();
    form.on_before_close_page(&page);
}

/// Redacts like the app does and returns the document that replaces the open one.
fn redact_and_reload(lib: &PdfiumLibrary, doc: &PdfDocument, form: Option<&PdfFormEnv>, page: usize, area: RectF, blackline: bool) -> (PdfDocument, Redaction) {
    let before = doc.save_to_bytes().expect("save");
    let open = |b| lib.open_document_from_bytes(b, None);
    let r = redact(doc, form, &before, &open, page, area, blackline).expect("redact");
    (open(r.bytes.clone()).expect("reopen"), r)
}

/// Everything readable in a PDF: its bytes, its streams decompressed, and hex strings decoded.
fn readable(bytes: &[u8]) -> Vec<u8> {
    let mut all = bytes.to_vec();
    let mut at = 0;
    while let Some(i) = find(&bytes[at..], b"stream\r\n") {
        let start = at + i + 8;
        let end = start + find(&bytes[start..], b"endstream").expect("endstream");
        all.extend(inflate(&bytes[start..end]));
        at = end + 9;
    }
    // UTF-16 text reads like Latin-1 once the zero bytes are gone.
    let narrow: Vec<u8> = all.iter().copied().filter(|&b| b != 0).collect();
    let hex: Vec<u8> = {
        let digits: Vec<u8> = all.iter().filter_map(|&b| (b as char).to_digit(16).map(|d| d as u8)).collect();
        let pairs = |o: usize| digits[o.min(digits.len())..].chunks_exact(2).map(|p| p[0] << 4 | p[1]).filter(|&b| b != 0).collect::<Vec<u8>>();
        [pairs(0), pairs(1)].concat()
    };
    [all, narrow, hex].concat()
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Decompresses what PDFium wrote; nothing if it isn't compressed.
fn inflate(data: &[u8]) -> Vec<u8> {
    zpdf::inflate::inflate(data, 1 << 30).unwrap_or_default()
}


/// Each fixture hides the word SECRET in another place a redaction has to reach: field values,
/// appearances, signatures, thumbnails, hidden text, lists shared between pages.
fn redaction_leaves_nothing_readable(lib: &PdfiumLibrary) {
    let area = RectF { left: 140.0, right: 360.0, bottom: 610.0, top: 660.0 };
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixture("redact")).expect("fixtures").map(|e| e.expect("entry").path()).collect();
    files.sort();
    assert!(files.len() > 20);
    let mut leaks = Vec::new();
    for path in &files {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let doc = lib.open_document(path, None).expect("open");
        assert!(find(&readable(&doc.save_to_bytes().expect("save")), b"SECRET").is_some(), "{name}: the check can see the secret");
        let form = doc.init_form_env();
        let (clean, result) = redact_and_reload(lib, &doc, form.as_ref(), 0, area, true);
        assert_eq!(clean.page_count(), doc.page_count());
        // A picture that another page visibly shows stays there, and the user is told.
        let shown_elsewhere = name.ends_with("_twopages");
        assert_eq!(result.also_on, if shown_elsewhere { vec![1] } else { vec![] }, "{name}");
        let text = readable(&clean.save_to_bytes().expect("save"));
        if !shown_elsewhere {
            if let Some(at) = find(&text, b"SECRET") {
                leaks.push(format!("{name}: ...{}", String::from_utf8_lossy(&text[at.saturating_sub(40)..(at + 20).min(text.len())])));
            }
        }
        if name != "img_emptypage" && doc.page_count() > 1 {
            assert!(page_text(&clean, 1).contains("hello"), "{name}: the other page is unchanged");
        }
        if !name.contains("form_") && page_text(&doc, 0).contains("hello") {
            assert!(page_text(&clean, 0).contains("hello"), "{name}: the rest of the page is unchanged");
        }
    }
    assert!(leaks.is_empty(), "still readable:\n{}", leaks.join("\n"));
}

/// Pixels that clearly differ, except in `area` (page coordinates of a page at 1px per point).
fn differing(a: &(Vec<u8>, i32, i32), b: &(Vec<u8>, i32, i32), area: Option<RectF>) -> usize {
    let (w, h) = (a.1, a.2);
    assert_eq!((w, h), (b.1, b.2));
    let differs = |k: &i32| {
        let (x, y) = ((k % w) as f32, (h - 1 - k / w) as f32);
        let k = (*k * 4) as usize;
        !area.is_some_and(|r| x > r.left - 3.0 && x < r.right + 3.0 && y > r.bottom - 3.0 && y < r.top + 3.0) && (0..3).any(|c| a.0[k + c].abs_diff(b.0[k + c]) > 60)
    };
    (0..w * h).filter(differs).count()
}

/// Pages with features PDFium can't write back, and secrets in resources that several pages
/// share: nothing may be readable, and everything outside the box has to look as before.
/// (Hand-made files; in most, page 2 lists the resources of page 1 without drawing them.)
fn redaction_keeps_everything_else(lib: &PdfiumLibrary) {
    let area = RectF { left: 140.0, right: 360.0, bottom: 610.0, top: 660.0 };
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixture("rewrite")).expect("fixtures").map(|e| e.expect("entry").path()).collect();
    files.sort();
    assert!(files.len() > 15);
    let mut problems = Vec::new();
    for path in &files {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let password = name.starts_with("enc_").then_some("test");
        let target = if name.ends_with("_p2") { 2 } else { 0 };
        let doc = lib.open_document(path, password).expect("open");
        let looks = |d: &PdfDocument| (0..d.page_count()).map(|i| render(&d.load_page(i).expect("page"))).collect::<Vec<_>>();
        let old = looks(&doc);
        let before = doc.save_to_bytes().expect("save");
        let form = doc.init_form_env();
        let open = |b| lib.open_document_from_bytes(b, password);
        let r = redact(&doc, form.as_ref(), &before, &open, target, area, true).unwrap_or_else(|e| panic!("{name}: {e}"));
        let clean = open(r.bytes).expect("reopen");
        assert_eq!(lib.open_document_from_bytes(clean.save_to_bytes().expect("save"), None).is_err(), password.is_some(), "{name}: stays protected");
        // In these, page 2 shows the same picture, so it has to stay there.
        let shown_on: &[usize] = if name.ends_with("_damage") { &[1] } else { &[] };
        let text = readable(&clean.save_unprotected().expect("save"));
        // Bars that end inside the box must not tell how far they reached.
        let secret: &[u8] = if name == "bars" { b"70.07" } else { b"SECRET" };
        if find(&text, secret).is_some() != !shown_on.is_empty() {
            problems.push(format!("{name}: wrong content left"));
        }
        if r.also_on != shown_on {
            problems.push(format!("{name}: says it is also on {:?}", r.also_on));
        }
        for (i, (a, b)) in old.iter().zip(&looks(&clean)).enumerate() {
            // A page that became a picture has slightly different edges, and patterns shift a little.
            let most = if i == target && r.as_picture { a.0.len() / 4 / 50 } else { 0 };
            let n = differing(a, b, (i == target).then_some(area));
            if n > most {
                problems.push(format!("{name}: {n} pixels of page {} changed", i + 1));
            }
        }
        let rewritable = !["d_", "f_", "k_", "a_pattern"].iter().any(|p| name.starts_with(p));
        assert_eq!(r.as_picture, !rewritable, "{name}: becomes a picture only if it has to");
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// A text edit on a page PDFium can't write back is noticed; adding something is always safe.
fn edits_never_damage_the_page(lib: &PdfiumLibrary) {
    for name in ["d_inline", "d_sh", "d_tiling", "d_tr7", "d_cmyk"] {
        let doc = lib.open_document(&fixture(&format!("rewrite/{name}.pdf")), None).expect("open");
        let look = || render(&doc.load_page(0).expect("page"));
        let old = look();
        let stamp = zpdf::editor::insert_stamp_checkmark(&doc, 0, 100.0, 100.0, 20.0).expect("stamp");
        let area = RectF { left: 85.0, right: 115.0, bottom: 85.0, top: 115.0 };
        assert_eq!(differing(&old, &look(), Some(area)), 0, "{name}: a stamp leaves the rest alone");
        zpdf::editor::remove_page_object(&doc, 0, stamp).expect("undo");
        assert_eq!(differing(&old, &look(), None), 0, "{name}: and so does taking it off");
        let (index, text, _) = hit_test_text_object(&doc.load_page(0).expect("page"), 55.0, 755.0, 6.0).expect("text");
        match edit_text_run(&doc, 0, index, &text, "help") {
            Ok(edit) => assert!(edit.disturbed, "{name}: goes unnoticed"),
            Err(e) => assert!(e.contains("can't edit"), "{name}: {e}"),
        }
    }

    // Here a group of objects borrows an image that the page itself doesn't use.
    let stamped = |name: &str| {
        let doc = lib.open_document(&fixture(&format!("rewrite/{name}.pdf")), None).expect("open");
        assert!(zpdf::editor::has_groups(&doc.load_page(0).expect("page")));
        zpdf::editor::adds_safely(&doc, 0, |d| zpdf::editor::insert_stamp_checkmark(d, 0, 100.0, 100.0, 20.0))
    };
    assert!(stamped("b_fallback_leak").is_err());
    assert!(stamped("a_formsharesres").is_ok());
}

/// The value of a redacted field must be gone from the file, wherever it was stored.
fn form_redaction_leaves_no_value(lib: &PdfiumLibrary) {
    let doc = lib.open_document(&fixture("form.pdf"), None).expect("open");
    let form = doc.init_form_env();
    let f = form.as_ref().expect("form");
    {
        let page = doc.load_page(0).expect("page");
        f.on_after_load_page(&page);
        f.on_mouse_move(&page, 0, 140.0, 686.0);
        f.on_lbutton_down(&page, 0, 140.0, 686.0);
        f.on_lbutton_up(&page, 0, 140.0, 686.0);
        f.replace_selection(&page, "TYPEDSECRET");
        f.kill_focus();
        f.on_before_close_page(&page);
    }
    let before = readable(&doc.save_to_bytes().expect("save"));
    let secrets = ["TYPEDSECRET", "SHAREDSECRET", "READONLYSECRET", "COMMENTSECRET"];
    for s in secrets {
        assert!(find(&before, s.as_bytes()).is_some(), "{s} is in the file to begin with");
    }
    let area = RectF { left: 120.0, right: 410.0, bottom: 290.0, top: 700.0 };
    let (clean, _) = redact_and_reload(lib, &doc, form.as_ref(), 0, area, true);
    let after = readable(&clean.save_to_bytes().expect("save"));
    for s in secrets {
        assert!(find(&after, s.as_bytes()).is_none(), "{s} is still readable after redaction");
    }
}

/// Dark pixels on a page: text the font can't draw leaves none.
fn ink(doc: &PdfDocument, left: usize, right: usize) -> usize {
    let (buf, w, _) = render(&doc.load_page(0).expect("page"));
    buf.chunks_exact(4).enumerate().filter(|(i, p)| (left..right).contains(&(i % w as usize)) && p[1] < 128).count()
}

const KEPT_FONT: TextEdit = TextEdit { similar_font: false, disturbed: false };
const SIMILAR_FONT: TextEdit = TextEdit { similar_font: true, disturbed: false };

/// Letters missing from an embedded font must not end up invisible or as empty boxes.
fn text_edits_stay_visible(lib: &PdfiumLibrary) {
    let edit = |file: &str, new: &str| {
        let doc = lib.open_document(&fixture(&format!("fonts/{file}.pdf")), None).expect("open");
        let page = doc.load_page(0).expect("page");
        let (index, old, _) = hit_test_text_object(&page, 60.0, 610.0, 4.0).expect("text");
        drop(page);
        let result = edit_text_run(&doc, 0, index, &old, new).unwrap_or_else(|e| panic!("{file} -> {new}: {e}"));
        assert!(page_text(&doc, 0).contains(new), "{file} -> {new}: got {:?}", page_text(&doc, 0));
        (doc, result)
    };
    assert_eq!(edit("subset", "olleH").1, KEPT_FONT);
    assert_eq!(edit("subset", "Hell o").1, KEPT_FONT);
    assert_eq!(edit("subset_box", "olleH").1, KEPT_FONT);
    for file in ["subset", "subset_box"] {
        let (doc, result) = edit(file, "Zebra park");
        assert_eq!(result, SIMILAR_FONT, "{file}");
        assert!(ink(&doc, 50, 78) > 50 && ink(&doc, 150, 250) > 200, "{file}: the new letters are drawn");
    }
    // Words set apart by position only: the font has no space to type.
    assert_eq!(edit("nospace", "Hello worl").1, SIMILAR_FONT);
    // The page says how the text reads; that has to follow the edit.
    assert_eq!(edit("actualtext", "Hexxo").1, KEPT_FONT);
    assert!(!page_text(&edit("actualtext", "Hel").0, 0).contains("Hello"));
    // "fi" is a single shape here, so a lone f or i can't be shown with this font.
    assert_eq!(edit("ligature", "ofice").1, SIMILAR_FONT);
}

/// Letters a font lacks are either shown with another font or refused, never silently replaced.
fn typed_text_is_never_garbled(lib: &PdfiumLibrary) {
    let doc = lib.create_empty_document().expect("doc");
    doc.new_page(0, 612.0, 792.0).expect("page");
    insert_new_text_run(&doc, 0, "Caf\u{e9} \u{20ac}5", 50.0, 700.0, 20.0).expect("western text");
    match zpdf::fonts::find_covering("Za\u{17c}\u{f3}\u{142}\u{107} \u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}", zpdf::fonts::Style::default()) {
        Ok(_) => {
            let idx = insert_new_text_run(&doc, 0, "Za\u{17c}\u{f3}\u{142}\u{107} \u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}", 50.0, 600.0, 20.0).expect("Polish and Russian");
            // Survives saving with the font cut down to the glyphs in use.
            let bytes = doc.save_to_bytes().expect("save");
            println!("[text] embedded font subset: file is {} bytes", bytes.len());
            assert!(bytes.len() < 300_000, "the whole font was embedded");
            let again = lib.open_document_from_bytes(bytes, None).expect("reopen");
            let text = page_text(&again, 0);
            assert!(text.contains("Za\u{17c}\u{f3}\u{142}\u{107}") && text.contains("\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}"), "got {text:?}");
            // The font stays complete in memory: new letters still work after a save.
            edit_text_run(&doc, 0, idx, "Za", "\u{17b}\u{f3}\u{142}w \u{416}").expect("edit with new letters");
        }
        Err(e) => {
            assert_ne!(std::env::var("ZPDF_REQUIRE_PDFIUM").as_deref(), Ok("1"), "Windows ships Arial: {e}");
            println!("[text] SKIPPED fallback font: {e}");
        }
    }
    // No font is offered for scripts PDFium would write wrongly.
    let err = edit_text_run(&doc, 0, 0, "Caf\u{e9} \u{20ac}5", "Caf\u{e9} \u{5d0}").expect_err("Hebrew");
    assert!(err.contains('\u{5d0}'), "names the letter: {err}");
    assert!(page_text(&doc, 0).contains("Caf\u{e9} \u{20ac}5"), "a refused edit changes nothing");
}

/// On a page with /Rotate, new content is placed so it reads normally on screen.
fn new_content_is_upright_on_rotated_pages(lib: &PdfiumLibrary) {
    for rotation in 0..4 {
        let doc = lib.create_empty_document().expect("doc");
        doc.new_page(0, 400.0, 400.0).expect("page").set_rotation(rotation);
        // Top half red, bottom half blue.
        let px: Vec<u8> = (0..64).flat_map(|i| if i < 32 { [0, 0, 255, 255] } else { [255, 0, 0, 255] }).collect();
        insert_image_object(&doc, 0, 8, 8, px, 100.0, 100.0, 200.0, 200.0).expect("image");
        let (buf, w, _) = render(&doc.load_page(0).expect("page"));
        let at = |x: i32, y: i32| &buf[((y * w + x) * 4) as usize..][..3];
        assert_eq!(at(200, 130), [0, 0, 255], "rotation {rotation}: image top");
        assert_eq!(at(200, 270), [255, 0, 0], "rotation {rotation}: image bottom");

        let doc = lib.create_empty_document().expect("doc");
        doc.new_page(0, 400.0, 400.0).expect("page").set_rotation(rotation);
        insert_new_text_run(&doc, 0, "Hello there", 200.0, 200.0, 20.0).expect("text");
        let (buf, w, h) = render(&doc.load_page(0).expect("page"));
        let dark: Vec<(i32, i32)> = (0..w * h).filter(|i| buf[(i * 4) as usize] < 128).map(|i| (i % w, i / w)).collect();
        let span = |f: fn(&(i32, i32)) -> i32| dark.iter().map(f).max().unwrap() - dark.iter().map(f).min().unwrap();
        assert!(span(|p| p.0) > 3 * span(|p| p.1), "rotation {rotation}: text runs across the screen");
        assert!(dark.iter().all(|p| p.0 >= 198), "rotation {rotation}: text starts at the click");
    }
}

fn moving_and_copying_pages(lib: &PdfiumLibrary) {
    let doc = lib.create_empty_document().expect("doc");
    for i in 0..4 {
        doc.new_page(i, 612.0, 792.0).expect("page");
        insert_new_text_run(&doc, i, &format!("Page{i}"), 50.0, 700.0, 20.0).expect("text");
    }
    let order = |d: &PdfDocument| (0..d.page_count()).map(|i| page_text(d, i).trim().replace("Page", "")).collect::<String>();
    for (from, to) in [(0, 3), (3, 0), (1, 2), (2, 1), (0, 1)] {
        let before = order(&doc);
        doc.move_page(from, to).expect("move");
        assert_eq!(order(&doc).chars().nth(to), before.chars().nth(from), "{from} -> {to}");
        doc.move_page(to, from).expect("move back");
        assert_eq!(order(&doc), before, "moving back undoes {from} -> {to}");
    }
    assert!(doc.move_page(0, 4).is_err());

    let part = lib.create_empty_document().expect("doc");
    part.import_pages(&doc, &[2, 0], 0).expect("extract");
    assert_eq!(order(&part), "20");
    doc.import_pages(&part, &[0, 1], 1).expect("insert");
    assert_eq!(order(&doc), "020123");
}

/// Printed pages carry neither the form-field tint nor coloured ClearType edges.
fn printing_has_no_screen_effects(lib: &PdfiumLibrary) {
    let doc = lib.open_document(&fixture("form.pdf"), None).expect("open");
    let form = doc.init_form_env().expect("form");
    let page = doc.load_page(0).expect("page");
    form.on_after_load_page(&page);
    let (w, h) = (612, 792);
    let coloured = |b: &[u8]| b.chunks_exact(4).filter(|p| p[0] != p[1] || p[1] != p[2]).count();
    let mut buf = vec![0u8; (w * h * 4) as usize];
    page.render_region(&mut buf, w, h, w * 4, 0, 0, w, h, Some(form.raw)).expect("screen");
    assert!(coloured(&buf) > 1000, "fields are tinted on screen");
    page.render_for_print(&mut buf, w, h, 0, Some(&form)).expect("print");
    // The comment icon is the only colour on this page.
    assert!(coloured(&buf) < 600, "{} coloured pixels on paper", coloured(&buf));
    form.on_before_close_page(&page);
}

fn saving_keeps_the_existing_file_identity(lib: &PdfiumLibrary, dir: &Path) {
    let path = dir.join("identity.pdf");
    let doc = build_sample(lib);
    doc.save_to_file(&path).expect("first save");
    let stream = PathBuf::from(format!("{}:zpdf-test", path.display()));
    let streams = std::fs::write(&stream, b"kept").is_ok(); // NTFS only
    doc.save_to_file(&path).expect("second save");
    if streams && !cfg!(target_env = "gnu") {
        assert_eq!(std::fs::read(&stream).ok().as_deref(), Some(&b"kept"[..]), "alternate streams survive a save");
    }
    let leftovers = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains("zpdf-tmp")).count();
    assert_eq!(leftovers, 0, "no temporary files left behind");
    assert_eq!(lib.open_document(&path, None).expect("reopen").page_count(), 2);
}
