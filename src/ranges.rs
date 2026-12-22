//! Page ranges as people type them: "1-3, 5, 8-".

/// Parses `text` into zero-based page indices, in the order typed. An open end ("8-") runs to the
/// last page. Errors are sentences for the user.
pub fn parse(text: &str, page_count: usize) -> Result<Vec<usize>, String> {
    let page = |s: &str| -> Result<usize, String> {
        let n: usize = s.trim().parse().map_err(|_| format!("\u{201c}{}\u{201d} isn't a page number.", s.trim()))?;
        if n == 0 || n > page_count {
            return Err(format!("Page {n} doesn't exist. This document has {page_count}."));
        }
        Ok(n)
    };
    let mut out = Vec::new();
    for part in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let (from, to) = match part.split_once(['-', '\u{2013}']) {
            Some((a, b)) => {
                let from = if a.trim().is_empty() { 1 } else { page(a)? };
                (from, if b.trim().is_empty() { page_count } else { page(b)? })
            }
            None => {
                let n = page(part)?;
                (n, n)
            }
        };
        if from > to {
            return Err(format!("Write the range as {to}-{from}."));
        }
        // Each page once: PDFium can import duplicates, but nobody types "1-5, 3" to get two 3s.
        for i in from - 1..to {
            if !out.contains(&i) {
                out.push(i);
            }
        }
    }
    if out.is_empty() {
        return Err("Type the pages to save, for example 1-3, 5.".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn accepts_what_people_type() {
        assert_eq!(parse("1-3, 5", 9).unwrap(), [0, 1, 2, 4]);
        assert_eq!(parse(" 8- ", 9).unwrap(), [7, 8]);
        assert_eq!(parse("-2;9", 9).unwrap(), [0, 1, 8]);
        assert_eq!(parse("4,1,4", 9).unwrap(), [3, 0]);
        assert_eq!(parse("2\u{2013}3", 9).unwrap(), [1, 2]);
    }

    #[test]
    fn explains_what_is_wrong() {
        for bad in ["", " , ", "0", "10", "3-1", "x", "1-2-3", "99999999999999999999999"] {
            assert!(parse(bad, 9).is_err(), "{bad:?} was accepted");
        }
    }
}
