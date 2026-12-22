//! The "More" menu and the page context menu. Every entry is a `Cmd`, so labels, shortcuts and
//! enabled states live in one place (`commands`).

use super::app::*;
use super::commands::{self, Cmd};
use super::win32::*;

/// First id of the recent-files entries; commands use 1-based indices below it.
const RECENT_BASE: usize = 1000;

struct Builder<'a> {
    app: &'a App,
    /// Page the page commands act on.
    page: usize,
    cmds: Vec<Cmd>,
}

impl Builder<'_> {
    fn cmd(&mut self, cmd: Cmd) -> MenuItem {
        self.cmds.push(cmd);
        let keys = cmd.keys();
        let label = if keys.is_empty() { cmd.label().to_string() } else { format!("{}\t{keys}", cmd.label()) };
        let grey = if cmd.enabled_on(self.app, self.page) { 0 } else { MF_GRAYED };
        let check = if cmd.active(self.app) { MF_CHECKED } else { 0 };
        MenuItem::Item(self.cmds.len(), label, grey | check)
    }

    fn list(&mut self, cmds: &[Option<Cmd>]) -> Vec<MenuItem> {
        cmds.iter().map(|c| c.map_or(MenuItem::Separator, |c| self.cmd(c))).collect()
    }
}

const PAGE_CMDS: [Option<Cmd>; 13] = [
    Some(Cmd::RotateCw),
    Some(Cmd::RotateCcw),
    None,
    Some(Cmd::MovePageUp),
    Some(Cmd::MovePageDown),
    None,
    Some(Cmd::InsertBlankBefore),
    Some(Cmd::InsertBlankAfter),
    Some(Cmd::InsertPdf),
    None,
    Some(Cmd::ExtractPages),
    None,
    Some(Cmd::DeletePage),
];

fn run_choice(app: &mut App, cmds: &[Cmd], page: usize, id: usize) {
    if id >= RECENT_BASE {
        if let Some(p) = app.recent.get(id - RECENT_BASE).cloned() {
            super::doc_ops::open_recent(app, &p);
        }
    } else if let Some(cmd) = id.checked_sub(1).and_then(|i| cmds.get(i)) {
        commands::run_on(app, *cmd, page);
    }
}

pub fn show_more(app: &mut App) {
    let r = app.buttons.iter().find(|b| b.cmd == Cmd::More).map(|b| b.rect).unwrap_or(RECT::xywh(0, 0, 0, app.toolbar_h));
    let page = app.current_page();
    let mut b = Builder { app, page, cmds: Vec::new() };
    let recent: Vec<MenuItem> = app
        .recent
        .iter()
        .enumerate()
        .map(|(i, p)| {
            // A lone & would become an underline in the menu.
            let name = p.file_name().map(|n| n.to_string_lossy().replace('&', "&&")).unwrap_or_default();
            MenuItem::Item(RECENT_BASE + i, name, 0)
        })
        .collect();
    let mut items = b.list(&[Some(Cmd::Open)]);
    if !recent.is_empty() {
        items.push(MenuItem::Sub("Open &recent", recent));
    }
    items.extend(b.list(&[Some(Cmd::Save), Some(Cmd::SaveAs), Some(Cmd::Print), Some(Cmd::Close), None]));
    if app.doc.is_some() {
        let tools = [Tool::Pan, Tool::Select, Tool::Edit, Tool::Highlight, Tool::StampCheck, Tool::StampCross, Tool::Redact];
        let mut tools: Vec<Option<Cmd>> = tools.into_iter().map(|t| Some(Cmd::Tool(t))).collect();
        tools.extend([None, Some(Cmd::InsertImage), Some(Cmd::PasteImage)]);
        items.extend(b.list(&[Some(Cmd::Undo), Some(Cmd::Redo), Some(Cmd::Search), None]));
        items.push(MenuItem::Sub("&Tools", b.list(&tools)));
        items.push(MenuItem::Sub("&Pages", b.list(&PAGE_CMDS)));
        let view = [
            Some(Cmd::ZoomIn),
            Some(Cmd::ZoomOut),
            Some(Cmd::ActualSize),
            Some(Cmd::FitWidth),
            Some(Cmd::FitPage),
            None,
            Some(Cmd::GoToPage),
            Some(Cmd::ToggleSidebar),
        ];
        items.push(MenuItem::Sub("&View", b.list(&view)));
        items.push(MenuItem::Separator);
    }
    items.extend(b.list(&[Some(Cmd::DefaultApp), Some(Cmd::Shortcuts), Some(Cmd::About)]));
    let cmds = b.cmds;
    let id = show_menu(app.hwnd, r.left, r.bottom, &items);
    run_choice(app, &cmds, page, id);
}

pub fn show_page_menu(app: &mut App, page: usize, x: i32, y: i32) {
    let mut b = Builder { app, page, cmds: Vec::new() };
    let items = b.list(&PAGE_CMDS);
    let cmds = b.cmds;
    let id = show_menu(app.hwnd, x, y, &items);
    run_choice(app, &cmds, page, id);
}
