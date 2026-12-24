//! Printing through the standard Windows print dialog. Each page is rasterised at up to 300 dpi
//! turned if that suits the paper better, and scaled to fit the printable area.

use super::app::*;
use super::win32::*;
use std::ptr;

pub fn print(app: &mut App) {
    super::doc_ops::commit_gizmo(app);
    app.blur_form();
    let Some(doc) = app.doc.as_ref() else { return };
    let count = doc.page_count().min(u16::MAX as usize) as u16;
    if count == 0 {
        return;
    }
    let mut pd: PRINTDLGW = unsafe { std::mem::zeroed() };
    pd.lStructSize = std::mem::size_of::<PRINTDLGW>() as u32;
    pd.hwndOwner = app.hwnd;
    pd.Flags = PD_RETURNDC | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE;
    pd.nMinPage = 1;
    pd.nMaxPage = count;
    pd.nFromPage = 1;
    pd.nToPage = count;
    pd.nCopies = 1;
    if unsafe { PrintDlgW(&mut pd) } == 0 || pd.hDC.is_null() {
        return;
    }
    let (from, to) = if pd.Flags & PD_PAGENUMS != 0 {
        (pd.nFromPage.max(1) as usize - 1, (pd.nToPage as usize).min(count as usize))
    } else {
        (0, count as usize)
    };
    let hdc = pd.hDC;
    let copies = pd.nCopies.max(1) as usize;
    let result = (0..copies).try_fold(0, |n, _| print_pages(app, hdc, from, to).map(|p| n + p));
    unsafe {
        DeleteDC(hdc);
        if !pd.hDevMode.is_null() {
            GlobalFree(pd.hDevMode);
        }
        if !pd.hDevNames.is_null() {
            GlobalFree(pd.hDevNames);
        }
    }
    match result {
        Ok(n) => app.toast(format!("Sent {n} page{} to the printer", if n == 1 { "" } else { "s" }), ToastKind::Success),
        Err(e) if e == "cancelled" => app.toast("Printing cancelled", ToastKind::Info),
        Err(e) => app.toast(format!("Printing failed: {e}"), ToastKind::Error),
    }
}

/// Shows progress and reports whether the user pressed Esc. No other input is acted on meanwhile.
fn step(app: &mut App, text: String) -> bool {
    app.toast(text, ToastKind::Info);
    unsafe {
        let dc = GetDC(app.hwnd);
        if !dc.is_null() {
            super::paint::paint(app, dc);
            ReleaseDC(app.hwnd, dc);
        }
        let mut cancelled = false;
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, app.hwnd, WM_KEYDOWN, WM_KEYDOWN, PM_REMOVE) != 0 {
            cancelled |= msg.wParam as i32 == VK_ESCAPE;
        }
        cancelled
    }
}

fn print_pages(app: &mut App, hdc: HDC, from: usize, to: usize) -> Result<usize, String> {
    let (pw, ph, dpi) = unsafe { (GetDeviceCaps(hdc, HORZRES), GetDeviceCaps(hdc, VERTRES), GetDeviceCaps(hdc, LOGPIXELSX).max(72)) };
    let render_dpi = dpi.min(300) as f64;
    let Some(doc) = app.doc.as_ref() else { return Ok(0) };
    let name = wide(&doc.name());
    let di = DOCINFOW { cbSize: std::mem::size_of::<DOCINFOW>() as i32, lpszDocName: name.as_ptr(), lpszOutput: ptr::null(), lpszDatatype: ptr::null(), fwType: 0 };
    if unsafe { StartDocW(hdc, &di) } <= 0 {
        return Err("the printer refused the job".into());
    }
    let abort = |why: String| {
        unsafe { AbortDoc(hdc) };
        Err(why)
    };
    for i in from..to {
        if step(app, format!("Printing page {} of {}  ·  Esc cancels", i - from + 1, to - from)) {
            return abort("cancelled".into());
        }
        let Some(doc) = app.doc.as_ref() else { return abort("the document was closed".into()) };
        let (w_pt, h_pt) = doc.pdf.page_size(i).unwrap_or((612.0, 792.0));
        // A landscape page on portrait paper (or the reverse) is turned to use the whole sheet.
        let turn = (w_pt > h_pt) != (pw > ph) && w_pt != h_pt;
        let (w_pt, h_pt) = if turn { (h_pt, w_pt) } else { (w_pt, h_pt) };
        // Cap the raster at ~64 megapixels so huge pages (posters, plans) still print.
        let px_scale = (64e6 / ((w_pt as f64 * render_dpi / 72.0) * (h_pt as f64 * render_dpi / 72.0)).max(1.0)).sqrt().min(1.0);
        let rw = (w_pt as f64 * render_dpi / 72.0 * px_scale).round().max(1.0) as i32;
        let rh = (h_pt as f64 * render_dpi / 72.0 * px_scale).round().max(1.0) as i32;
        let form = doc.form.as_ref();
        let mut px = vec![0u8; rw as usize * rh as usize * 4];
        let drawn = doc.pages.with_page(&doc.pdf, form, i, |p| p.render_for_print(&mut px, rw, rh, turn as i32, form));
        if !matches!(drawn, Some(Ok(()))) {
            return abort(format!("couldn't draw page {}", i + 1));
        }
        // Fit into the printable area, centred.
        let scale = (pw as f64 / rw as f64).min(ph as f64 / rh as f64);
        let (dw, dh) = ((rw as f64 * scale) as i32, (rh as f64 * scale) as i32);
        let dest = RECT::xywh((pw - dw) / 2, (ph - dh) / 2, dw, dh);
        let bmi = BITMAPINFO::bgra(rw, rh);
        let sent = unsafe {
            StartPage(hdc) > 0 && {
                SetStretchBltMode(hdc, HALFTONE);
                SetBrushOrgEx(hdc, 0, 0, ptr::null_mut());
                StretchDIBits(hdc, dest.left, dest.top, dw, dh, 0, 0, rw, rh, px.as_ptr() as *const _, &bmi, 0, SRCCOPY);
                EndPage(hdc) > 0
            }
        };
        if !sent {
            return abort(format!("the printer stopped at page {}", i + 1));
        }
    }
    if unsafe { EndDoc(hdc) } <= 0 {
        return Err("the printer didn't accept the job".into());
    }
    Ok(to - from)
}
