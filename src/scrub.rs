// zPDF: Zero-dependency native Rust PDF viewer & editor
// Module: removes copies of redacted content that PDFium's API can't reach

//! A PDF keeps the same information in several places: a field's value sits next to its picture, a
//! thumbnail shows the page, hidden "actual text" repeats it for screen readers. PDFium removes
//! what is drawn; this module cleans up the rest, working on the bytes PDFium has just written.
//!
//! Entries are blanked with spaces, so nothing moves and the file's cross-reference table stays
//! valid. Names and structure are never encrypted, so this works for protected files as well. An
//! object that was only used by a blanked entry is dropped the next time PDFium saves.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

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

    /// Skips stream data; `self.at` is just after the "stream" keyword.
    fn skip_stream(&mut self, length: Option<usize>) -> Option<()> {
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
        self.at = match length.and_then(|n| self.at.checked_add(n)).and_then(ends_at) {
            Some(end) => end,
            None => self.at + self.b[self.at..].windows(9).position(|w| w == b"endstream")? + 9,
        };
        Some(())
    }
}

/// A complete PDF as written by PDFium: every object in the clear, no object streams.
pub struct PdfFile {
    bytes: Vec<u8>,
    objects: BTreeMap<u32, Value>,
    root: u32,
}

impl PdfFile {
    pub fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        let (objects, root) = Self::read(&bytes).ok_or("this PDF has a structure zPDF can't clean completely")?;
        Ok(PdfFile { bytes, objects, root })
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    fn read(bytes: &[u8]) -> Option<(BTreeMap<u32, Value>, u32)> {
        let mut p = Parser { b: bytes, at: 0 };
        let mut objects = BTreeMap::new();
        let mut root = None;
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
                }
                p.skip_stream(length)?;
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
            }
        }
        Some((objects, root?))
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

    /// Object numbers of the pages, in order.
    fn pages(&self) -> Vec<u32> {
        let mut pages = Vec::new();
        let mut seen = HashSet::new();
        let mut todo: Vec<u32> = self.catalog().and_then(|c| c.reference("Pages")).into_iter().collect();
        while let Some(n) = todo.pop() {
            let Some(d) = self.object(n) else { continue };
            if !seen.insert(n) {
                continue;
            }
            if d.has("Kids") {
                todo.extend(self.items(d.get("Kids")).iter().rev().filter_map(|v| if let Value::Ref(n) = v { Some(*n) } else { None }));
            } else {
                pages.push(n);
            }
        }
        pages
    }

    /// Images and forms a page can draw, including those inside its forms, patterns and annotations.
    fn page_xobjects(&self, page: u32) -> BTreeSet<u32> {
        let mut found = BTreeSet::new();
        // Resources can be inherited from the page tree.
        let mut node = Some(page);
        let mut todo: Vec<&Dict> = Vec::new();
        for _ in 0..MAX_DEPTH {
            let Some(d) = node.and_then(|n| self.object(n)) else { break };
            if let Some(r) = self.sub_dict(d, "Resources") {
                todo.push(r);
                break;
            }
            node = d.reference("Parent");
        }
        let mut looks: Vec<(&Value, usize)> = Vec::new();
        for annot in self.object(page).map(|d| self.items(d.get("Annots"))).unwrap_or_default() {
            if let Some(Value::Dict(a)) = self.resolve(annot) {
                looks.extend(a.get("AP").map(|v| (v, 0)));
            }
        }
        // /AP holds one picture per state, or a dictionary of them.
        while let Some((look, level)) = looks.pop() {
            let Some(Value::Dict(d)) = self.resolve(look) else { continue };
            todo.extend(self.sub_dict(d, "Resources"));
            if level < 2 && !d.has("Length") {
                looks.extend(d.0.iter().map(|e| (&e.value, level + 1)));
            }
        }
        while let Some(resources) = todo.pop() {
            for kind in ["XObject", "Pattern"] {
                let Some(list) = self.sub_dict(resources, kind) else { continue };
                for e in &list.0 {
                    let Value::Ref(n) = e.value else { continue };
                    if found.insert(n) {
                        todo.extend(self.object(n).and_then(|d| self.sub_dict(d, "Resources")));
                    }
                }
            }
        }
        found
    }

    /// Images and forms that page `index` could draw in `before` and no longer can.
    pub fn removed_xobjects(&self, before: &PdfFile, index: usize) -> BTreeSet<u32> {
        let of = |f: &PdfFile| f.pages().get(index).map(|&p| f.page_xobjects(p)).unwrap_or_default();
        of(before).difference(&of(self)).copied().collect()
    }

    /// Pages whose resources still lead to one of `objects`.
    pub fn pages_using(&self, objects: &BTreeSet<u32>) -> Vec<usize> {
        if objects.is_empty() {
            return Vec::new();
        }
        self.pages().iter().enumerate().filter(|(_, &p)| !self.page_xobjects(p).is_disjoint(objects)).map(|(i, _)| i).collect()
    }

    /// Which of `objects` are in the file at all.
    pub fn present(&self, objects: &BTreeSet<u32>) -> BTreeSet<u32> {
        objects.iter().copied().filter(|n| self.objects.contains_key(n)).collect()
    }

    /// Blanks every resource entry that names one of `objects`, so the next save drops them.
    pub fn forget(mut self, objects: &BTreeSet<u32>) -> Vec<u8> {
        let mut blank = Vec::new();
        let mut todo: Vec<&Value> = self.objects.values().collect();
        while let Some(v) = todo.pop() {
            match v {
                Value::Dict(d) => {
                    for e in &d.0 {
                        match &e.value {
                            Value::Ref(n) if objects.contains(n) => blank.push(e.span.clone()),
                            v => todo.push(v),
                        }
                    }
                }
                Value::Array(a) => todo.extend(a),
                _ => {}
            }
        }
        for span in blank {
            self.bytes[span].fill(b' ');
        }
        self.bytes
    }

    /// Blanks what can still give away content removed from page `index`:
    /// - everything in annotations and form fields marked with `REMOVED_MARK`, and the value a
    ///   field shares with its parent and its other boxes
    /// - the XML copy of a form's data (XFA)
    /// - the page's thumbnail and other programs' private page data
    /// - text alternatives in the structure tree for that page
    pub fn scrub_redacted(mut self, index: usize) -> Vec<u8> {
        let mut blank: Vec<Range<usize>> = Vec::new();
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
        for span in blank {
            self.bytes[span].fill(b' ');
        }
        self.bytes
    }

    fn collect_fields(&self, blank: &mut Vec<Range<usize>>) {
        let mark = REMOVED_MARK.to_str().unwrap_or_default();
        let mut signature = false;
        for d in self.objects.values().filter_map(|v| if let Value::Dict(d) = v { Some(d) } else { None }) {
            if !d.has(mark) {
                continue;
            }
            // Keep only what ties the empty shell into the document.
            const KEEP: [&str; 8] = ["Type", "Subtype", "FT", "Ff", "Kids", "Parent", "Rect", "P"];
            blank.extend(d.0.iter().filter(|e| !KEEP.iter().any(|k| k.as_bytes() == e.key)).map(|e| e.span.clone()));
            signature |= d.name("FT") == Some(b"Sig");
            if d.name("Subtype") != Some(b"Widget") {
                continue;
            }
            let mut node = self.sub_dict(d, "Parent");
            for level in 0..MAX_DEPTH {
                let Some(parent) = node else { break };
                take(parent, &["V", "DV", "RV", "TU", "I"], blank);
                signature |= parent.name("FT") == Some(b"Sig");
                if parent.name("FT") != Some(b"Btn") {
                    take(parent, &["Opt"], blank); // the choices of a list
                }
                // Other boxes of the same field show the same value. (Radio buttons each stand
                // for a different one.)
                if level == 0 && !d.has("T") && parent.name("FT").is_some_and(|t| t != b"Btn") {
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
        let out = PdfFile::parse(bytes.clone()).unwrap().scrub_redacted(0);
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
                f.scrub_redacted(0);
            }
        }
        let deep = format!("1 0 obj\r\n{}\r\nendobj\r\n", "[".repeat(100_000));
        assert!(PdfFile::parse(file(&deep)).is_err());
        assert!(PdfFile::parse(file("1 0 obj\r\n<</Type/ObjStm/Length 0>>stream\r\n\r\nendstream\r\nendobj\r\n")).is_err());
    }
}
