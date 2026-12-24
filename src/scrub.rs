// zPDF: Zero-dependency native Rust PDF viewer & editor
// Module: removes copies of redacted content that PDFium's API can't reach

//! A PDF keeps the same information in several places: a field's value sits next to its picture, a
//! thumbnail shows the page, hidden "actual text" repeats it for screen readers. PDFium removes
//! what is drawn; this module cleans up the rest, working on the bytes PDFium has just written.
//!
//! Entries are blanked with spaces, so nothing moves and the file's cross-reference table stays
//! valid. Names and structure are never encrypted, so this works for protected files as well. An
//! object that was only used by a blanked entry is dropped the next time PDFium saves.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

/// Set on annotations before PDFium removes them from the page, to recognise them if something
/// else (the form's field list, a pop-up, the structure tree) keeps them in the file.
pub const REMOVED_MARK: &std::ffi::CStr = c"zPDFRemoved";

/// Real files nest a handful of levels; the limit only stops hostile ones.
const MAX_DEPTH: usize = 100;

enum Value {
    Dict(Dict),
    Array(Vec<Value>),
    Ref(u32),
    Name(Vec<u8>),
    Other,
}

struct Entry {
    key: Vec<u8>,
    /// Bytes of the key and its value.
    span: Range<usize>,
    value: Value,
}

#[derive(Default)]
struct Dict(Vec<Entry>);

impl Dict {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|e| e.key == key.as_bytes()).map(|e| &e.value)
    }

    fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    fn name(&self, key: &str) -> Option<&[u8]> {
        match self.get(key) {
            Some(Value::Name(n)) => Some(n),
            _ => None,
        }
    }

    fn reference(&self, key: &str) -> Option<u32> {
        match self.get(key) {
            Some(Value::Ref(n)) => Some(*n),
            _ => None,
        }
    }
}

struct Parser<'a> {
    b: &'a [u8],
    at: usize,
}

fn is_space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.at).copied()
    }

    fn starts_with(&self, s: &[u8]) -> bool {
        self.b.get(self.at..).is_some_and(|r| r.starts_with(s))
    }

    fn skip_space(&mut self) {
        while let Some(c) = self.peek() {
            if c == b'%' {
                while self.peek().is_some_and(|c| c != b'\n' && c != b'\r') {
                    self.at += 1;
                }
            } else if is_space(c) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// A run of regular characters: a number or a keyword.
    fn word(&mut self) -> &[u8] {
        let start = self.at;
        while self.peek().is_some_and(|c| !is_space(c) && !is_delimiter(c)) {
            self.at += 1;
        }
        &self.b[start..self.at]
    }

    fn integer(&mut self) -> Option<u32> {
        let start = self.at;
        let n = std::str::from_utf8(self.word()).ok().filter(|s| s.bytes().all(|c| c.is_ascii_digit())).and_then(|s| s.parse().ok());
        if n.is_none() {
            self.at = start;
        }
        n
    }

    fn name(&mut self) -> Vec<u8> {
        self.at += 1; // '/'
        let raw = self.word();
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            match (raw[i], raw.get(i + 1).copied().and_then(hex), raw.get(i + 2).copied().and_then(hex)) {
                (b'#', Some(h), Some(l)) => {
                    out.push(h << 4 | l);
                    i += 3;
                }
                (c, ..) => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        out
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_space();
        match self.peek()? {
            b'/' => Some(Value::Name(self.name())),
            b'(' => {
                let mut open = 0;
                loop {
                    match self.peek()? {
                        b'\\' => self.at += 1,
                        b'(' => open += 1,
                        b')' => open -= 1,
                        _ => {}
                    }
                    self.at += 1;
                    if open == 0 {
                        return Some(Value::Other);
                    }
                }
            }
            b'<' if self.starts_with(b"<<") => {
                self.at += 2;
                let mut dict = Dict::default();
                loop {
                    self.skip_space();
                    if self.starts_with(b">>") {
                        self.at += 2;
                        return Some(Value::Dict(dict));
                    }
                    if self.peek()? != b'/' {
                        return None;
                    }
                    let start = self.at;
                    let key = self.name();
                    let value = self.value(depth + 1)?;
                    dict.0.push(Entry { key, span: start..self.at, value });
                }
            }
            b'<' => {
                self.at += self.b[self.at..].iter().position(|&c| c == b'>')? + 1;
                Some(Value::Other)
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    if self.peek()? == b']' {
                        self.at += 1;
                        return Some(Value::Array(items));
                    }
                    items.push(self.value(depth + 1)?);
                }
            }
            c if is_delimiter(c) => None,
            _ => {
                // "12 0 R" is a reference; anything else starting with a number is that number.
                if let Some(n) = self.integer() {
                    let after = self.at;
                    self.skip_space();
                    if self.integer().is_some() {
                        self.skip_space();
                        if self.word() == b"R" {
                            return Some(Value::Ref(n));
                        }
                    }
                    self.at = after;
                } else if self.word().is_empty() {
                    return None;
                }
                Some(Value::Other)
            }
        }
    }

    /// Skips stream data and returns where it is; `self.at` is just after the "stream" keyword.
    fn skip_stream(&mut self, length: Option<usize>) -> Option<Range<usize>> {
        if self.starts_with(b"\r\n") {
            self.at += 2;
        } else if self.peek().is_some_and(|c| c == b'\n' || c == b'\r') {
            self.at += 1;
        }
        let ends_at = |at: usize| {
            let mut p = Parser { b: self.b, at };
            while p.peek().is_some_and(is_space) {
                p.at += 1;
            }
            p.starts_with(b"endstream").then_some(p.at + 9)
        };
        let start = self.at;
        if let Some((n, end)) = length.and_then(|n| Some((n, ends_at(start.checked_add(n)?)?))) {
            self.at = end;
            return Some(start..start + n);
        }
        let n = self.b[start..].windows(9).position(|w| w == b"endstream")?;
        self.at = start + n + 9;
        Some(start..start + n)
    }
}

/// Resources that can hold content of their own. (Colour spaces and shadings only describe colours.)
const RESOURCE_KINDS: [&str; 5] = ["XObject", "Pattern", "ExtGState", "Properties", "Font"];
/// Keys that lead from content back to the document around it.
const NOT_CONTENT: [&[u8]; 8] = [b"Resources", b"Parent", b"P", b"Pg", b"Popup", b"Dest", b"A", b"StructParent"];

type Names = Rc<HashSet<Vec<u8>>>;

/// What it takes to draw something.
#[derive(Default)]
struct Drawn {
    /// Objects: images, forms, patterns and whatever they refer to.
    objects: BTreeSet<u32>,
    /// Resource entries, by where they start in the file.
    entries: HashSet<usize>,
    /// Resource entries written out in place, as bytes.
    inline: HashSet<Vec<u8>>,
}

/// Traces of redacted content in resource lists. See `PdfFile::leftovers`.
pub struct Leftovers {
    /// Objects nothing draws any more.
    pub gone: BTreeSet<u32>,
    /// The entries that still name them.
    entries: Vec<Range<usize>>,
    /// Pages that still draw an image, form or pattern the page has lost.
    pub also_on: Vec<usize>,
}

/// A complete PDF as written by PDFium: every object in the clear, no object streams.
pub struct PdfFile {
    bytes: Vec<u8>,
    objects: BTreeMap<u32, Value>,
    /// Where each stream's data is.
    streams: BTreeMap<u32, Range<usize>>,
    root: u32,
    protected: bool,
    /// Names in content streams, by object. None: can't be read.
    names: RefCell<HashMap<u32, Option<Names>>>,
}

/// Everything about a file that `PdfFile::read` finds.
struct Contents {
    objects: BTreeMap<u32, Value>,
    streams: BTreeMap<u32, Range<usize>>,
    root: u32,
    protected: bool,
}

impl PdfFile {
    pub fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        let Contents { objects, streams, root, protected } = Self::read(&bytes).ok_or("this PDF has a structure zPDF can't clean completely")?;
        Ok(PdfFile { bytes, objects, streams, root, protected, names: RefCell::default() })
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Whether strings and streams are encrypted.
    pub fn is_protected(&self) -> bool {
        self.protected
    }

    fn read(bytes: &[u8]) -> Option<Contents> {
        let mut p = Parser { b: bytes, at: 0 };
        let mut objects = BTreeMap::new();
        let mut streams = BTreeMap::new();
        let mut root = None;
        let mut protected = false;
        loop {
            p.skip_space();
            let Some(number) = p.integer() else { break };
            p.skip_space();
            p.integer()?;
            p.skip_space();
            if p.word() != b"obj" {
                return None;
            }
            let value = p.value(0)?;
            p.skip_space();
            if p.starts_with(b"stream") {
                p.at += 6;
                let Value::Dict(d) = &value else { return None };
                let length = d.0.iter().find(|e| e.key == b"Length").and_then(|e| {
                    let text = std::str::from_utf8(&bytes[e.span.clone()]).ok()?;
                    text.trim_start_matches("/Length").trim().parse().ok()
                });
                if d.name("Type") == Some(b"ObjStm") {
                    return None; // objects hidden inside would escape the clean-up
                }
                if d.name("Type") == Some(b"XRef") {
                    root = d.reference("Root");
                    protected = d.has("Encrypt");
                }
                streams.insert(number, p.skip_stream(length)?);
                p.skip_space();
            }
            if p.word() != b"endobj" {
                return None;
            }
            objects.insert(number, value);
        }
        if let Some(at) = bytes[p.at..].windows(7).position(|w| w == b"trailer") {
            p.at += at + 7;
            if let Some(Value::Dict(d)) = p.value(0) {
                root = d.reference("Root").or(root);
                protected |= d.has("Encrypt");
            }
        }
        Some(Contents { objects, streams, root: root?, protected })
    }

    fn resolve<'a>(&'a self, value: &'a Value) -> Option<&'a Value> {
        let mut v = value;
        for _ in 0..8 {
            match v {
                Value::Ref(n) => v = self.objects.get(n)?,
                _ => return Some(v),
            }
        }
        None
    }

    fn object(&self, number: u32) -> Option<&Dict> {
        match self.resolve(self.objects.get(&number)?)? {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }

    fn sub_dict<'a>(&'a self, d: &'a Dict, key: &str) -> Option<&'a Dict> {
        match self.resolve(d.get(key)?)? {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }

    /// The value itself, or the items of an array (references not followed).
    fn items<'a>(&'a self, value: Option<&'a Value>) -> Vec<&'a Value> {
        match value.map(|v| (v, self.resolve(v))) {
            Some((_, Some(Value::Array(a)))) => a.iter().collect(),
            Some((v, _)) => vec![v],
            None => Vec::new(),
        }
    }

    fn catalog(&self) -> Option<&Dict> {
        self.object(self.root)
    }

    /// Object numbers of the pages, in order. A page can be listed more than once.
    fn pages(&self) -> Vec<u32> {
        const MOST: usize = 1_000_000;
        fn walk(f: &PdfFile, n: u32, path: &mut Vec<u32>, pages: &mut Vec<u32>, steps: &mut usize) {
            *steps += 1;
            let Some(d) = f.object(n) else { return };
            if path.contains(&n) || path.len() > MAX_DEPTH || *steps > MOST {
                return;
            }
            if !d.has("Kids") {
                return pages.push(n);
            }
            path.push(n);
            for kid in f.items(d.get("Kids")) {
                if let Value::Ref(n) = kid {
                    walk(f, *n, path, pages, steps);
                }
            }
            path.pop();
        }
        let mut pages = Vec::new();
        if let Some(n) = self.catalog().and_then(|c| c.reference("Pages")) {
            walk(self, n, &mut Vec::new(), &mut pages, &mut 0);
        }
        pages
    }

    /// The names a content stream mentions, whatever for. None if it can't be read.
    fn names_in(&self, stream: u32) -> Option<Names> {
        if let Some(known) = self.names.borrow().get(&stream) {
            return known.clone();
        }
        let names = self.stream_data(stream).map(|data| {
            let mut p = Parser { b: &data, at: 0 };
            let mut names = HashSet::new();
            // Also looks into strings and image data: a name too many does no harm.
            while let Some(i) = data[p.at..].iter().position(|&c| c == b'/') {
                p.at += i;
                names.insert(p.name());
            }
            Rc::new(names)
        });
        self.names.borrow_mut().insert(stream, names.clone());
        names
    }

    /// A stream's data, decompressed. None for the rarer kinds of compression.
    fn stream_data(&self, number: u32) -> Option<Vec<u8>> {
        const LIMIT: usize = 256 << 20;
        let mut data = self.bytes.get(self.streams.get(&number)?.clone())?.to_vec();
        let d = self.object(number)?;
        if self.items(d.get("DecodeParms")).iter().any(|v| matches!(self.resolve(v), Some(Value::Dict(d)) if d.has("Predictor") || d.has("EarlyChange"))) {
            return None;
        }
        for filter in self.items(d.get("Filter")) {
            data = match self.resolve(filter)? {
                Value::Name(n) if n == b"FlateDecode" || n == b"Fl" => crate::inflate::inflate(&data, LIMIT)?,
                Value::Name(n) if n == b"LZWDecode" || n == b"LZW" => lzw(&data, LIMIT)?,
                Value::Name(n) if n == b"ASCIIHexDecode" || n == b"AHx" => ascii_hex(&data)?,
                Value::Name(n) if n == b"ASCII85Decode" || n == b"A85" => ascii_85(&data)?,
                _ => return None,
            };
        }
        Some(data)
    }

    /// All names in several content streams together.
    fn names_in_all<'a>(&self, streams: impl IntoIterator<Item = &'a Value>) -> Option<Names> {
        let mut all: Option<Names> = None;
        for v in streams {
            let Value::Ref(n) = v else { return None };
            let names = self.names_in(*n)?;
            all = Some(match all {
                None => names,
                Some(a) => Rc::new(a.union(&names).cloned().collect()),
            });
        }
        Some(all.unwrap_or_default())
    }

    /// Follows everything a page and its annotations draw.
    fn draw(&self, page: u32) -> Drawn {
        enum Work<'a> {
            /// Content that uses these names (None: possibly all) from these resources.
            Content(Option<Names>, &'a Dict),
            /// Something drawn; the resources are for forms without their own.
            Thing(&'a Value, Option<&'a Dict>),
        }
        let mut drawn = Drawn::default();
        let Some(dict) = self.object(page) else { return drawn };
        // Resources can be inherited from the page tree.
        let (mut resources, mut node) = (None, Some(dict));
        for _ in 0..MAX_DEPTH {
            let Some(d) = node else { break };
            resources = self.sub_dict(d, "Resources");
            if resources.is_some() {
                break;
            }
            node = self.sub_dict(d, "Parent");
        }
        let page_resources = resources;
        let mut todo: Vec<Work> = Vec::new();
        if let Some(r) = resources {
            todo.push(Work::Content(self.names_in_all(self.items(dict.get("Contents"))), r));
        }
        for annot in self.items(dict.get("Annots")) {
            if let Some(Value::Dict(a)) = self.resolve(annot) {
                todo.extend(a.get("AP").map(|v| Work::Thing(v, resources)));
            }
        }
        // Forms that borrow the resources of whatever draws them, with those resources.
        let mut borrowed: HashSet<(u32, *const Dict)> = HashSet::new();
        while let Some(work) = todo.pop() {
            let (value, around) = match work {
                Work::Content(names, resources) => {
                    // PDFium looks in the page's list for what a form's own list doesn't have.
                    let of_page = page_resources.filter(|r| !std::ptr::eq(*r, resources));
                    for (list, kind, fallback) in RESOURCE_KINDS.iter().flat_map(|&k| [(self.sub_dict(resources, k), k, false), (of_page.and_then(|r| self.sub_dict(r, k)), k, true)]) {
                        let Some(list) = list else { continue };
                        let own = if fallback { self.sub_dict(resources, kind) } else { None };
                        for e in list.0.iter().filter(|e| names.as_ref().is_none_or(|n| n.contains(&e.key))) {
                            if own.is_some_and(|own| own.0.iter().any(|o| o.key == e.key)) {
                                continue;
                            }
                            // Ordinary fonts hold letter shapes, not text.
                            if kind == "Font" && !matches!(self.resolve(&e.value), Some(Value::Dict(d)) if d.name("Subtype") == Some(b"Type3")) {
                                continue;
                            }
                            drawn.entries.insert(e.span.start);
                            if !matches!(e.value, Value::Ref(_)) {
                                drawn.inline.insert(self.bytes[e.span.clone()].to_vec());
                            }
                            todo.push(Work::Thing(&e.value, Some(resources)));
                        }
                    }
                    continue;
                }
                Work::Thing(value, around) => (value, around),
            };
            let (number, value) = match value {
                Value::Ref(n) => match self.objects.get(n) {
                    Some(v) => (Some(*n), v),
                    None => continue,
                },
                v => (None, v),
            };
            let d = match value {
                Value::Dict(d) => d,
                Value::Array(a) => {
                    if number.is_none_or(|n| drawn.objects.insert(n)) {
                        todo.extend(a.iter().map(|v| Work::Thing(v, around)));
                    }
                    continue;
                }
                Value::Ref(_) => {
                    todo.push(Work::Thing(value, around));
                    continue;
                }
                _ => {
                    drawn.objects.extend(number);
                    continue;
                }
            };
            if matches!(d.name("Type"), Some(b"Page" | b"Pages" | b"Catalog" | b"OCG" | b"OCMD" | b"StructElem" | b"StructTreeRoot")) {
                continue;
            }
            let own = self.sub_dict(d, "Resources");
            let is_type3 = d.name("Subtype") == Some(b"Type3");
            let is_content = is_type3 || number.is_some_and(|n| self.is_drawing(n, d));
            if let Some(n) = number {
                let first = drawn.objects.insert(n);
                let again = is_content && own.is_none() && around.is_some_and(|r| borrowed.insert((n, r)));
                if !first && !again {
                    continue;
                }
                if is_content {
                    if let Some(r) = own.or(around) {
                        let names = if is_type3 {
                            self.names_in_all(self.sub_dict(d, "CharProcs").into_iter().flat_map(|c| c.0.iter().map(|e| &e.value)))
                        } else {
                            self.names_in(n)
                        };
                        todo.push(Work::Content(names, r));
                    }
                }
            }
            todo.extend(d.0.iter().filter(|e| !NOT_CONTENT.contains(&&e.key[..])).map(|e| Work::Thing(&e.value, around)));
        }
        drawn
    }

    /// Finds what page `index` drew in `before` and doesn't draw in this version of the file.
    pub fn leftovers(&self, before: &PdfFile, index: usize) -> Leftovers {
        let pages = self.pages();
        let of = |f: &PdfFile, pages: &[u32]| pages.get(index).map(|&p| f.draw(p)).unwrap_or_default();
        let (old, new) = (of(before, &before.pages()), of(self, &pages));
        let mut gone: BTreeSet<u32> = old.objects.difference(&new.objects).copied().filter(|n| self.objects.contains_key(n)).collect();
        let pictures: BTreeSet<u32> = gone.iter().copied().filter(|&n| self.is_picture(n) || self.object(n).is_some_and(|d| d.name("Type") == Some(b"Metadata"))).collect();
        let mut used = new.entries;
        let mut also_on = Vec::new();
        for (i, &page) in pages.iter().enumerate() {
            if i == index || (gone.is_empty() && old.inline.is_empty()) {
                continue;
            }
            let other = self.draw(page);
            if !other.objects.is_disjoint(&pictures) {
                also_on.push(i);
            }
            gone.retain(|n| !other.objects.contains(n));
            used.extend(other.entries);
        }
        let mut entries = Vec::new();
        self.each_dict(|d| {
            for list in RESOURCE_KINDS.iter().filter_map(|k| self.sub_dict(d, k)) {
                entries.extend(list.0.iter().filter(|e| match &e.value {
                    Value::Ref(n) => gone.contains(n),
                    _ => !used.contains(&e.span.start) && old.inline.contains(&self.bytes[e.span.clone()]),
                }).map(|e| e.span.clone()));
            }
        });
        Leftovers { gone, entries, also_on }
    }

    /// A form or tiling pattern: a stream of drawing instructions.
    fn is_drawing(&self, number: u32, d: &Dict) -> bool {
        self.streams.contains_key(&number) && (d.has("BBox") || d.name("Subtype") == Some(b"Form"))
    }

    fn is_picture(&self, number: u32) -> bool {
        self.object(number).is_some_and(|d| self.is_drawing(number, d) || (self.streams.contains_key(&number) && d.name("Subtype") == Some(b"Image")))
    }

    /// Calls `f` for every dictionary in the file, however deep.
    fn each_dict<'a>(&'a self, mut f: impl FnMut(&'a Dict)) {
        let mut todo: Vec<&Value> = self.objects.values().collect();
        while let Some(v) = todo.pop() {
            match v {
                Value::Dict(d) => {
                    f(d);
                    todo.extend(d.0.iter().map(|e| &e.value));
                }
                Value::Array(a) => todo.extend(a),
                _ => {}
            }
        }
    }

    /// Which of the images and drawings in `objects` are in this file at all.
    pub fn pictures_left(&self, objects: &BTreeSet<u32>) -> BTreeSet<u32> {
        objects.iter().copied().filter(|&n| self.is_picture(n)).collect()
    }

    /// Blanks every entry that names one of `objects`, so the next save drops them.
    pub fn forget(mut self, objects: &BTreeSet<u32>) -> Vec<u8> {
        let mut blank = Vec::new();
        self.each_dict(|d| blank.extend(d.0.iter().filter(|e| matches!(&e.value, Value::Ref(n) if objects.contains(n))).map(|e| e.span.clone())));
        for span in blank {
            self.bytes[span].fill(b' ');
        }
        self.bytes
    }

    /// Everything that can still give away content removed from page `index`:
    /// - the resource entries in `leftovers`
    /// - everything in annotations and form fields marked with `REMOVED_MARK`, and the value a
    ///   field shares with its parent and its other boxes
    /// - the XML copy of a form's data (XFA)
    /// - the page's thumbnail and other programs' private page data
    /// - text alternatives in the structure tree for that page
    fn traces(&self, index: usize, leftovers: &Leftovers) -> Vec<Range<usize>> {
        let mut blank = leftovers.entries.clone();
        self.collect_fields(&mut blank);
        if let Some(c) = self.catalog() {
            take(c, &["PieceInfo"], &mut blank);
            if let Some(form) = self.sub_dict(c, "AcroForm") {
                take(form, &["XFA"], &mut blank);
            }
        }
        if let Some(&page) = self.pages().get(index) {
            if let Some(d) = self.object(page) {
                take(d, &["Thumb", "PieceInfo"], &mut blank);
            }
            self.collect_text_alternatives(page, &mut blank);
        }
        blank
    }

    /// Blanks the traces of content removed from page `index`. `original` is the same document as
    /// it is to be stored, if this is an unprotected copy of it.
    pub fn scrub_redacted(mut self, index: usize, leftovers: &Leftovers, original: Option<PdfFile>) -> Result<Vec<u8>, String> {
        let mut blank = self.traces(index, leftovers);
        if let Some(mut original) = original {
            let mut places = HashMap::new();
            for (n, v) in &self.objects {
                original.objects.get(n).and_then(|o| align(v, o, &mut places)).ok_or("this protected PDF can't be cleaned completely")?;
            }
            for span in &mut blank {
                *span = places.get(&span.start).cloned().ok_or("this protected PDF can't be cleaned completely")?;
            }
            std::mem::swap(&mut self.bytes, &mut original.bytes);
        }
        for span in blank {
            self.bytes[span].fill(b' ');
        }
        Ok(self.bytes)
    }

    /// A field's type, which it can share with its parents.
    fn field_type<'a>(&'a self, field: &'a Dict) -> Option<&'a [u8]> {
        let mut node = Some(field);
        for _ in 0..MAX_DEPTH {
            let d = node?;
            if d.has("FT") {
                return d.name("FT");
            }
            node = self.sub_dict(d, "Parent");
        }
        None
    }

    fn collect_fields(&self, blank: &mut Vec<Range<usize>>) {
        let mark = REMOVED_MARK.to_str().unwrap_or_default();
        let mut signature = false;
        let mut boxes_of: HashSet<*const Dict> = HashSet::new();
        for d in self.objects.values().filter_map(|v| if let Value::Dict(d) = v { Some(d) } else { None }) {
            if !d.has(mark) {
                continue;
            }
            // Keep only what ties the empty shell into the document.
            const KEEP: [&str; 8] = ["Type", "Subtype", "FT", "Ff", "Kids", "Parent", "Rect", "P"];
            blank.extend(d.0.iter().filter(|e| !KEEP.iter().any(|k| k.as_bytes() == e.key)).map(|e| e.span.clone()));
            if let Some(popup) = self.sub_dict(d, "Popup") {
                take(popup, &["Contents", "RC", "T", "Subj", "AP"], blank);
            }
            let kind = self.field_type(d);
            signature |= kind == Some(b"Sig");
            if d.name("Subtype") != Some(b"Widget") {
                continue;
            }
            let mut node = self.sub_dict(d, "Parent");
            for level in 0..MAX_DEPTH {
                let Some(parent) = node else { break };
                take(parent, &["V", "DV", "RV", "TU", "I"], blank);
                if kind != Some(b"Btn") {
                    take(parent, &["Opt"], blank); // the choices of a list
                }
                // Other boxes of the same field show the same value. (Radio buttons each stand
                // for a different one.)
                if level == 0 && !d.has("T") && kind.is_some_and(|t| t != b"Btn") && boxes_of.insert(parent) {
                    for kid in self.items(parent.get("Kids")) {
                        if let Some(Value::Dict(k)) = self.resolve(kid) {
                            take(k, &["V", "DV", "RV", "TU", "I", "Opt", "AP"], blank);
                        }
                    }
                }
                node = self.sub_dict(parent, "Parent");
            }
        }
        if signature {
            // The permissions entry refers to the signature too, and saving has voided it anyway.
            if let Some(c) = self.catalog() {
                take(c, &["Perms"], blank);
            }
        }
    }

    /// Blanks replacement text, descriptions and titles of structure elements with content on `page`.
    fn collect_text_alternatives(&self, page: u32, blank: &mut Vec<Range<usize>>) {
        let Some(tree) = self.catalog().and_then(|c| self.sub_dict(c, "StructTreeRoot")) else { return };
        // Parents come before their children here, so going backwards settles children first.
        struct Node<'a> {
            dict: &'a Dict,
            parent: usize,
            page: Option<u32>,
            on_page: bool,
            leaf: bool,
        }
        let mut nodes: Vec<Node> = vec![Node { dict: tree, parent: 0, page: None, on_page: false, leaf: false }];
        let mut seen = HashSet::new();
        let mut i = 0;
        while i < nodes.len() {
            let (dict, own_page) = (nodes[i].dict, nodes[i].page);
            for kid in self.items(dict.get("K")) {
                if let Value::Ref(n) = kid {
                    if !seen.insert(*n) {
                        continue;
                    }
                }
                match self.resolve(kid) {
                    // A structure element has a type (/S); other dictionaries point at content.
                    Some(Value::Dict(d)) => {
                        let at = d.reference("Pg").or(own_page);
                        if d.has("S") {
                            nodes.push(Node { dict: d, parent: i, page: at, on_page: false, leaf: !d.has("K") });
                        } else {
                            nodes[i].on_page |= at.is_none_or(|p| p == page);
                        }
                    }
                    Some(_) => nodes[i].on_page |= own_page.is_none_or(|p| p == page),
                    None => {}
                }
            }
            i += 1;
        }
        for i in (1..nodes.len()).rev() {
            let n = &nodes[i];
            let here = n.on_page || (n.leaf && n.page.is_none_or(|p| p == page));
            if here {
                take(n.dict, &["ActualText", "Alt", "E", "T"], blank);
                let parent = n.parent;
                nodes[parent].on_page = true;
            }
        }
    }
}

/// Records where each entry of `a` is in `b`, another copy of the same object.
fn align(a: &Value, b: &Value, places: &mut HashMap<usize, Range<usize>>) -> Option<()> {
    match (a, b) {
        (Value::Dict(a), Value::Dict(b)) if a.0.len() == b.0.len() => a.0.iter().zip(&b.0).try_for_each(|(a, b)| {
            places.insert(a.span.start, b.span.clone());
            (a.key == b.key).then_some(())?;
            align(&a.value, &b.value, places)
        }),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a.iter().zip(b).try_for_each(|(a, b)| align(a, b, places)),
        (Value::Ref(a), Value::Ref(b)) => (a == b).then_some(()),
        (Value::Name(a), Value::Name(b)) => (a == b).then_some(()),
        (Value::Other, Value::Other) => Some(()),
        _ => None,
    }
}

fn lzw(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let mut out: Vec<u8> = Vec::new();
    // Each code from 258 up is a stretch of the output.
    let mut table: Vec<Range<usize>> = Vec::new();
    let mut last: Option<Range<usize>> = None;
    let (mut held, mut bits, mut width) = (0u32, 0, 9);
    for &byte in data {
        held = held << 8 | byte as u32;
        bits += 8;
        if bits < width {
            continue;
        }
        bits -= width;
        let code = (held >> bits) as usize & ((1 << width) - 1);
        let start = out.len();
        match code {
            CLEAR => {
                table.clear();
                last = None;
                width = 9;
                continue;
            }
            END => return Some(out),
            0..=255 => out.push(code as u8),
            _ => {
                // The newest code may be the one being defined: the last stretch and one more.
                let from = table.get(code - 258).cloned().or_else(|| (code - 258 == table.len()).then(|| last.clone().map(|l| l.start..l.end + 1))?)?;
                for i in from {
                    out.push(*out.get(i)?);
                }
            }
        }
        if let Some(l) = last {
            if table.len() < 4096 - 258 {
                table.push(l.start..l.end + 1);
            }
        }
        last = Some(start..out.len());
        width = match table.len() + 258 + 1 {
            0..=511 => 9,
            512..=1023 => 10,
            1024..=2047 => 11,
            _ => 12,
        };
        if out.len() > limit {
            return None;
        }
    }
    None
}

fn ascii_hex(data: &[u8]) -> Option<Vec<u8>> {
    let end = data.iter().position(|&c| c == b'>').unwrap_or(data.len());
    let digits: Option<Vec<u8>> = data[..end].iter().filter(|c| !is_space(**c)).map(|&c| (c as char).to_digit(16).map(|d| d as u8)).collect();
    Some(digits?.chunks(2).map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0)).collect())
}

fn ascii_85(data: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut group) = (Vec::new(), Vec::new());
    for &c in data.iter().filter(|c| !is_space(**c)).take_while(|&&c| c != b'~') {
        match c {
            b'z' if group.is_empty() => out.extend([0; 4]),
            b'!'..=b'u' => group.push(c - b'!'),
            _ => return None,
        }
        if group.len() == 5 {
            out.extend(base_85(&group)?);
            group.clear();
        }
    }
    if group.len() > 1 {
        let n = group.len() - 1;
        group.resize(5, 84);
        out.extend(&base_85(&group)?[..n]);
    }
    Some(out)
}

fn base_85(group: &[u8]) -> Option<[u8; 4]> {
    let n = group.iter().fold(0u64, |n, &d| n * 85 + d as u64);
    u32::try_from(n).ok().map(u32::to_be_bytes)
}

/// Adds the spans of the entries named in `keys`.
fn take(d: &Dict, keys: &[&str], blank: &mut Vec<Range<usize>>) {
    blank.extend(d.0.iter().filter(|e| keys.iter().any(|k| k.as_bytes() == e.key)).map(|e| e.span.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(objects: &str) -> Vec<u8> {
        format!("%PDF-1.7\r\n%\u{a1}\u{b3}\r\n{objects}xref\r\n0 1\r\ntrailer\r\n<</Root 1 0 R /Size 9>>\r\nstartxref\r\n0\r\n%%EOF\r\n").into_bytes()
    }

    fn scrub(f: PdfFile) -> Vec<u8> {
        let l = f.leftovers(&f, 0);
        f.scrub_redacted(0, &l, None).unwrap()
    }

    #[test]
    fn text_encodings() {
        // The example in the PDF specification, and a code used while it is being defined.
        assert_eq!(lzw(&[0x80, 0x0b, 0x60, 0x50, 0x22, 0x0c, 0x0c, 0x85, 0x01], 99).as_deref(), Some(&[45, 45, 45, 45, 45, 65, 45, 45, 45, 66][..]));
        assert_eq!(lzw(&[0xff; 20], 99), None);
        assert_eq!(lzw(b"", 99), None);
        assert_eq!(ascii_hex(b"48 65 6C6c 7>zz").as_deref(), Some(&b"Hellp"[..]));
        assert_eq!(ascii_85(b"87cUR D]i,\"E bo7~>").as_deref(), Some(&b"Hello World"[..]));
        assert_eq!(ascii_85(b"\x7f"), None);
        assert_eq!(ascii_85(b"uuuuu"), None);
    }

    /// Two pages share one list of resources; the first stops drawing the picture in it.
    #[test]
    fn follows_what_content_draws() {
        let with = |one: &str, two: &str| {
            let stream = |n: u32, dict: &str, data: &str| format!("{n} 0 obj\r\n<<{dict}/Length {}>>stream\r\n{data}\r\nendstream\r\nendobj\r\n", data.len());
            let mut objects = String::from(concat!(
                "1 0 obj\r\n<</Type/Catalog/Pages 2 0 R >>\r\nendobj\r\n",
                "2 0 obj\r\n<</Kids[ 3 0 R  4 0 R  3 0 R ]/Type/Pages/Resources 5 0 R >>\r\nendobj\r\n",
                "3 0 obj\r\n<</Type/Page/Parent 2 0 R /Contents 6 0 R >>\r\nendobj\r\n",
                "4 0 obj\r\n<</Type/Page/Parent 2 0 R /Contents[ 7 0 R ]>>\r\nendobj\r\n",
                "5 0 obj\r\n<</XObject<</Pic 8 0 R /Logo 9 0 R >>/Properties<</M<</ActualText(X)>>>>>>\r\nendobj\r\n",
            ));
            objects += &stream(6, "", one);
            objects += &stream(7, "", two);
            objects += &stream(8, "/Subtype/Image", "PIC");
            objects += &stream(9, "/Subtype/Form/BBox[0 0 1 1]", "0 g");
            PdfFile::parse(file(&objects)).unwrap()
        };
        let before = with("/M BDC /Pic Do EMC /Logo Do", "/Logo Do");
        assert_eq!(before.pages(), [3, 4, 3]);
        let after = with("/Logo Do", "/Logo Do");
        let l = after.leftovers(&before, 1);
        assert!(l.gone.is_empty() && l.entries.is_empty(), "the second page never drew it");
        // The page is listed twice, so its other listing has lost the picture as well.
        let l = after.leftovers(&before, 0);
        assert_eq!((l.gone.iter().copied().collect::<Vec<_>>(), l.also_on.len()), (vec![8], 0));
        let text = String::from_utf8(after.scrub_redacted(0, &l, None).unwrap().split_off(20)).unwrap();
        assert!(!text.contains("/Pic") && !text.contains("ActualText") && text.contains("/Logo 9 0 R"));
        let shown = with("/Logo Do", "/Logo Do /Pic Do");
        let l = shown.leftovers(&before, 0);
        assert!(l.gone.is_empty());
        assert_eq!(l.also_on, [1]);
    }

    #[test]
    fn blanks_only_the_page_in_question() {
        let bytes = file(concat!(
            "1 0 obj\r\n<</Type/Catalog/Pages 2 0 R /StructTreeRoot 5 0 R /AcroForm<</Fields[ 8 0 R ]/XFA[(a)(b\\)c)]>>>>\r\nendobj\r\n",
            "2 0 obj\r\n<</Kids[ 3 0 R  4 0 R ]/Count 2/Type/Pages>>\r\nendobj\r\n",
            "3 0 obj\r\n<</Type/Page/Parent 2 0 R /Thumb 9 0 R /Rotate 90>>\r\nendobj\r\n",
            "4 0 obj\r\n<</Type/Page/Parent 2 0 R /Thu#6db 9 0 R >>\r\nendobj\r\n",
            "5 0 obj\r\n<</K[ 6 0 R  7 0 R ]>>\r\nendobj\r\n",
            "6 0 obj\r\n<</S/P/Pg 3 0 R /K 0/ActualText(ONE)>>\r\nendobj\r\n",
            "7 0 obj\r\n<</S/P/Pg 4 0 R /K 0/ActualText(TWO)>>\r\nendobj\r\n",
            "8 0 obj\r\n<</FT/Tx/T(name)/V(VALUE)/zPDFRemoved()/Subtype/Widget>>\r\nendobj\r\n",
            "9 0 obj\r\n<</Length 24>>stream\r\nendobj endstream (/V(X)\r\nendstream\r\nendobj\r\n",
        ));
        let out = scrub(PdfFile::parse(bytes.clone()).unwrap());
        assert_eq!(out.len(), bytes.len());
        let text = String::from_utf8_lossy(&out);
        for gone in ["ONE", "VALUE", "(name)", "XFA", "/Thumb 9", "zPDFRemoved"] {
            assert!(!text.contains(gone), "{gone} is still there");
        }
        for kept in ["TWO", "/Rotate 90", "/Thu#6db 9 0 R", "/FT/Tx", "/Subtype/Widget", "endobj endstream (/V(X)"] {
            assert!(text.contains(kept), "{kept} was removed");
        }
    }

    #[test]
    fn damaged_files_are_refused_without_panicking() {
        let good = file("1 0 obj\r\n<</Pages 2 0 R /A[1 2 (x)<41>null]>>\r\nendobj\r\n2 0 obj\r\n<</Kids[ 2 0 R ]/Parent 2 0 R >>\r\nendobj\r\n");
        assert!(PdfFile::parse(good.clone()).unwrap().pages().is_empty(), "a page tree that loops ends");
        for n in 0..good.len() {
            if let Ok(f) = PdfFile::parse(good[..n].to_vec()) {
                scrub(f);
            }
        }
        let deep = format!("1 0 obj\r\n{}\r\nendobj\r\n", "[".repeat(100_000));
        assert!(PdfFile::parse(file(&deep)).is_err());
        assert!(PdfFile::parse(file("1 0 obj\r\n<</Type/ObjStm/Length 0>>stream\r\n\r\nendstream\r\nendobj\r\n")).is_err());
    }
}
