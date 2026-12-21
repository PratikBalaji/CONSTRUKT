//! Splitting documents (specs, datasheets, notes) into passages to search.

use std::path::Path;

use crate::{read_capped, Error, Item};

/// The largest document CONSTRUKT will read (64 MiB).
pub const MAX_DOC_BYTES: u64 = 64 << 20;
/// Passages are built from whole paragraphs up to about this many bytes.
const TARGET: usize = 800;
/// Longer paragraphs are cut at about this many bytes.
const MAX_PASSAGE: usize = 1600;

/// Whether `path` looks like a plain-text document CONSTRUKT can read:
/// `.md`, `.markdown`, `.txt` or `.rst`.
#[must_use]
pub fn is_document(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["md", "markdown", "txt", "rst"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

/// Reads a document and splits it into passages, each an [`Item`] of kind
/// `"document"` named after the file, with the line it starts on.
///
/// # Errors
///
/// Fails if the file cannot be read or is larger than [`MAX_DOC_BYTES`].
pub fn read_document(path: &Path) -> Result<Vec<Item>, Error> {
    let bytes = read_capped(path, MAX_DOC_BYTES)?;
    let text = String::from_utf8_lossy(&bytes);
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into(),
    );
    Ok(passages(&text)
        .into_iter()
        .map(|(line, text)| Item {
            kind: "document".to_owned(),
            name: name.clone(),
            source: path.display().to_string(),
            line: Some(line),
            text,
        })
        .collect())
}

/// Splits text into passages of whole paragraphs, each with the line it
/// starts on. A Markdown heading is kept at the front of the passages
/// under it, so a passage still says what section it belongs to.
///
/// ```
/// let text = "# Reset\n\nThe counter clears when rst_n is low.\n\n# Clock\n\nRuns at 50 MHz.\n";
/// let parts = construkt_text::docs::passages(text);
/// assert_eq!(parts[0], (1, "# Reset\nThe counter clears when rst_n is low.".to_owned()));
/// assert_eq!(parts[1].0, 5);
/// ```
#[must_use]
pub fn passages(text: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut heading: Option<String> = None;
    let mut current: Option<(usize, String)> = None;
    // A paragraph being read: its text, and where in that text each source
    // line starts (byte offset, line number), so a cut piece knows its line.
    let mut paragraph: Option<(String, Vec<(usize, usize)>)> = None;

    let flush_paragraph = |paragraph: &mut Option<(String, Vec<(usize, usize)>)>,
                           current: &mut Option<(usize, String)>,
                           out: &mut Vec<(usize, String)>,
                           heading: &Option<String>| {
        let Some((text, starts)) = paragraph.take() else {
            return;
        };
        // Pieces come in order, so the line cursor only moves forward.
        let mut next = 0;
        for (at, piece) in cut(&text) {
            while next + 1 < starts.len() && starts[next + 1].0 <= at {
                next += 1;
            }
            let line = starts[next].1;
            match current {
                Some((_, body)) if body.len() + piece.len() < TARGET => {
                    body.push('\n');
                    body.push_str(&piece);
                }
                _ => {
                    if let Some(done) = current.take() {
                        out.push(done);
                    }
                    let body = match heading {
                        Some(h) if !piece.starts_with('#') => format!("{h}\n{piece}"),
                        _ => piece,
                    };
                    *current = Some((line, body));
                }
            }
        }
    };

    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end();
        if line.trim().is_empty() {
            flush_paragraph(&mut paragraph, &mut current, &mut out, &heading);
            continue;
        }
        if line.starts_with('#') {
            // A new section: close what came before it.
            flush_paragraph(&mut paragraph, &mut current, &mut out, &heading);
            if let Some(done) = current.take() {
                out.push(done);
            }
            heading = Some(line.trim().to_owned());
            current = Some((i + 1, line.trim().to_owned()));
            continue;
        }
        match &mut paragraph {
            Some((body, starts)) => {
                body.push(' ');
                starts.push((body.len(), i + 1));
                body.push_str(line.trim());
            }
            None => paragraph = Some((line.trim().to_owned(), vec![(0, i + 1)])),
        }
    }
    flush_paragraph(&mut paragraph, &mut current, &mut out, &heading);
    if let Some(done) = current.take() {
        out.push(done);
    }
    // A heading with nothing under it is not worth searching.
    out.retain(|(_, body)| body.lines().count() > 1 || !body.starts_with('#'));
    out
}

/// Cuts a long paragraph at spaces into pieces of at most [`MAX_PASSAGE`]
/// bytes, each with the byte offset in `text` where it starts.
fn cut(text: &str) -> Vec<(usize, String)> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > MAX_PASSAGE {
        let mut end = MAX_PASSAGE;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let at = rest[..end].rfind(' ').filter(|&i| i > 0).unwrap_or(end);
        pieces.push((text.len() - rest.len(), rest[..at].to_owned()));
        rest = rest[at..].trim_start();
    }
    if !rest.is_empty() {
        pieces.push((text.len() - rest.len(), rest.to_owned()));
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paragraphs_are_cut_at_spaces() {
        let word = "flipflop ";
        let text = word.repeat(500);
        let parts = passages(&text);
        assert!(parts.len() >= 3, "{}", parts.len());
        assert!(parts.iter().all(|(_, p)| p.len() <= MAX_PASSAGE + 1));
        assert!(parts.iter().all(|(_, p)| !p.contains("flipfl ")));
    }

    #[test]
    fn cut_pieces_start_on_their_own_line() {
        // One paragraph of 60 lines; every word names the line it is on.
        let lines: Vec<String> = (1..=60)
            .map(|n| format!("w{n:02}a w{n:02}b w{n:02}c w{n:02}d w{n:02}e w{n:02}f"))
            .collect();
        let text = lines.join("\n");
        let parts = passages(&text);
        assert!(parts.len() >= 2, "{}", parts.len());
        assert_eq!(parts[0].0, 1);
        for (line, body) in &parts {
            // The piece's first word is on the line it reports.
            let first = body.split(' ').next().unwrap();
            assert!(lines[line - 1].contains(first), "line {line}: {first:?}");
        }
    }

    #[test]
    fn handles_odd_input() {
        assert_eq!(passages(""), Vec::new());
        assert_eq!(passages("#\n#\n\n"), Vec::new());
        let long = passages("é".repeat(2000).as_str());
        assert_eq!(long.len(), 3);
    }

    #[test]
    fn recognizes_documents() {
        assert!(is_document(Path::new("spec.MD")));
        assert!(is_document(Path::new("notes.txt")));
        assert!(!is_document(Path::new("chip.gds")));
    }
}
