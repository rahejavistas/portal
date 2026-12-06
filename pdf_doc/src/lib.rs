use printpdf::*;

pub const PAGE_WIDTH_MM: f32 = 210.0;
pub const PAGE_HEIGHT_MM: f32 = 297.0;
pub const MARGIN_MM: f32 = 20.0;
pub const BOTTOM_MARGIN_MM: f32 = 20.0;

/// Minimal line-based PDF builder — invoices/receipts/NOCs/statements are all just
/// title + a handful of label/value lines + an optional table, nothing needs real
/// layout. Uses only the PDF standard-14 Helvetica font, so no font file ships with
/// the repo. Starts a new page automatically when content runs past the bottom margin.
pub struct SimpleDoc {
    doc: PdfDocument,
    pages: Vec<PdfPage>,
    ops: Vec<Op>,
    pub y: f32,
    /// Where `y` starts on every page.
    pub top_y: f32,
    /// Where the PDF text cursor actually is right now, in Mm from the page origin.
    /// `Op::SetTextCursor` compiles to the PDF `Td` operator, which moves the cursor by
    /// an OFFSET from its current position, not to an absolute point — every call here
    /// must pass the delta from this, not the raw target coordinates, or text after the
    /// first line ends up positioned off the page. Resets to (0, 0) on every new `BT`
    /// (initial page and every page break), since that's where a fresh text section's
    /// cursor starts.
    cursor_mm: (f32, f32),
}

impl SimpleDoc {
    pub fn new(title: &str) -> Self {
        let mut s = Self {
            doc: PdfDocument::new(title),
            pages: Vec::new(),
            ops: Vec::new(),
            y: PAGE_HEIGHT_MM - MARGIN_MM,
            top_y: PAGE_HEIGHT_MM - MARGIN_MM,
            cursor_mm: (0.0, 0.0),
        };
        s.ops.push(Op::StartTextSection);
        s
    }

    pub fn ensure_space(&mut self, needed_mm: f32) {
        if self.y - needed_mm < BOTTOM_MARGIN_MM {
            self.ops.push(Op::EndTextSection);
            let page = PdfPage::new(
                Mm(PAGE_WIDTH_MM),
                Mm(PAGE_HEIGHT_MM),
                std::mem::take(&mut self.ops),
            );
            self.pages.push(page);
            self.y = self.top_y;
            self.cursor_mm = (0.0, 0.0);
            self.ops.push(Op::StartTextSection);
        }
    }

    pub fn move_cursor_to(&mut self, x: f32, y: f32) {
        let (last_x, last_y) = self.cursor_mm;
        self.ops.push(Op::SetTextCursor {
            pos: Point::new(Mm(x - last_x), Mm(y - last_y)),
        });
        self.cursor_mm = (x, y);
    }

    /// Places `text` at absolute `(x, self.y)` without advancing `y` — the building
    /// block for both single-column lines and multi-column table rows, where several
    /// `text_at` calls share one row before a single `advance_line`.
    pub fn text_at(&mut self, x: f32, text: &str, size: f32, bold: bool) {
        self.ops.push(Op::SetFont {
            font: PdfFontHandle::Builtin(if bold {
                BuiltinFont::HelveticaBold
            } else {
                BuiltinFont::Helvetica
            }),
            size: Pt(size),
        });
        self.ops.push(Op::SetLineHeight { lh: Pt(size) });
        self.move_cursor_to(x, self.y);
        self.ops.push(Op::ShowText {
            items: vec![TextItem::Text(text.to_string())],
        });
    }

    pub fn advance_line(&mut self, size: f32) {
        self.y -= size / 2.0 + 2.0;
    }

    pub fn line(&mut self, text: &str, size: f32) {
        self.ensure_space(size / 2.0);
        self.text_at(MARGIN_MM, text, size, false);
        self.advance_line(size);
    }

    pub fn bold_line(&mut self, text: &str, size: f32) {
        self.ensure_space(size / 2.0);
        self.text_at(MARGIN_MM, text, size, true);
        self.advance_line(size);
    }

    /// Left-aligned label at the margin, right-aligned label starting at a fixed
    /// column — the "Customer ID ... Date" / "GST No: ... TAX INVOICE" pairing the
    /// reference bill uses throughout its header. Not true right-justification (no
    /// font-metrics table available), just a second fixed column, which reads the same
    /// for short labels like these.
    pub fn two_col_line(&mut self, left: &str, right: &str, size: f32, right_x: f32, bold: bool) {
        self.ensure_space(size / 2.0);
        if !left.is_empty() {
            self.text_at(MARGIN_MM, left, size, bold);
        }
        if !right.is_empty() {
            self.text_at(right_x, right, size, bold);
        }
        self.advance_line(size);
    }

    /// Helvetica isn't monospace and this has no real glyph-width table to measure
    /// against, so every width-dependent layout decision (wrapping, centering) uses
    /// this same estimate — Helvetica's known average advance width (~0.5em).
    pub fn estimate_width_mm(text: &str, size: f32) -> f32 {
        let avg_char_width_mm = size * 0.5 * 0.352778;
        text.chars().count() as f32 * avg_char_width_mm
    }

    /// Wraps `text` into rows that fit within the page margins, without printing them —
    /// the shared building block `wrapped_line`/`centered_wrapped_line` split on.
    pub fn wrap_to_rows(text: &str, size: f32) -> Vec<String> {
        let avg_char_width_mm = size * 0.5 * 0.352778;
        let usable_width_mm = PAGE_WIDTH_MM - 2.0 * MARGIN_MM;
        let max_chars = ((usable_width_mm / avg_char_width_mm).floor() as usize).max(20);
        Self::wrap_words(text, max_chars)
    }

    /// Greedy word wrap at `max_chars`; a word longer than that is split across rows.
    pub fn wrap_words(text: &str, max_chars: usize) -> Vec<String> {
        let max_chars = max_chars.max(1);
        let mut rows = Vec::new();
        let mut current = String::new();
        let mut current_len = 0;
        for word in text.split(' ') {
            let chars: Vec<char> = word.chars().collect();
            let mut rest = chars.as_slice();
            while rest.len() > max_chars {
                if current_len > 0 {
                    rows.push(std::mem::take(&mut current));
                    current_len = 0;
                }
                let (head, tail) = rest.split_at(max_chars);
                rows.push(head.iter().collect());
                rest = tail;
            }
            let word_len = rest.len();
            if current_len > 0 && current_len + 1 + word_len > max_chars {
                rows.push(std::mem::take(&mut current));
                current_len = 0;
            }
            if current_len > 0 {
                current.push(' ');
                current_len += 1;
            }
            current.extend(rest);
            current_len += word_len;
        }
        if current_len > 0 {
            rows.push(current);
        }
        rows
    }

    /// Word-wraps `text` to fit within the page margins before printing, one `line()`
    /// call per wrapped row — keeps long dynamic text (bank details, notes) from
    /// silently running off the page edge, which `line()` alone does nothing to
    /// prevent.
    pub fn wrapped_line(&mut self, text: &str, size: f32) {
        for row in Self::wrap_to_rows(text, size) {
            self.line(&row, size);
        }
    }

    /// Horizontally centers `text` on the page, estimating its width the same way
    /// `wrapped_line` estimates wrap points. Falls back to the left margin if the
    /// estimated width would push it past the margin (long single "word" with nowhere
    /// to wrap).
    pub fn centered_line(&mut self, text: &str, size: f32, bold: bool) {
        self.ensure_space(size / 2.0);
        let width = Self::estimate_width_mm(text, size);
        let x = ((PAGE_WIDTH_MM - width) / 2.0).max(MARGIN_MM);
        self.text_at(x, text, size, bold);
        self.advance_line(size);
    }

    /// Centered version of `wrapped_line` — each wrapped row is independently centered,
    /// the way a letterhead's address block reads.
    pub fn centered_wrapped_line(&mut self, text: &str, size: f32) {
        for row in Self::wrap_to_rows(text, size) {
            self.centered_line(&row, size, false);
        }
    }

    pub fn space(&mut self, mm: f32) {
        self.y -= mm;
    }

    /// A bolder divider than `rule()` — two hairlines close together, used to set the
    /// letterhead block off from the invoice body.
    pub fn double_rule(&mut self) {
        self.rule();
        self.space(0.8);
        self.rule();
    }

    pub fn rule(&mut self) {
        self.ensure_space(4.0);
        self.ops.push(Op::SetOutlineThickness { pt: Pt(0.5) });
        self.ops.push(Op::SetOutlineColor {
            col: Color::Rgb(Rgb {
                r: 0.6,
                g: 0.6,
                b: 0.6,
                icc_profile: None,
            }),
        });
        self.ops.push(Op::DrawLine {
            line: Line {
                points: vec![
                    LinePoint {
                        p: Point::new(Mm(MARGIN_MM), Mm(self.y)),
                        bezier: false,
                    },
                    LinePoint {
                        p: Point::new(Mm(PAGE_WIDTH_MM - MARGIN_MM), Mm(self.y)),
                        bezier: false,
                    },
                ],
                is_closed: false,
            },
        });
        self.y -= 4.0;
    }

    /// Light dashed separator from `from_x` to the right margin, centred in a small gap
    /// below the previous row.
    pub fn dashed_rule(&mut self, from_x: f32) {
        self.ensure_space(6.0);
        self.y -= 1.2;
        let line_y = self.y + 3.1;
        self.ops.push(Op::SetOutlineThickness { pt: Pt(0.3) });
        self.ops.push(Op::SetOutlineColor {
            col: Color::Rgb(Rgb {
                r: 0.7,
                g: 0.7,
                b: 0.7,
                icc_profile: None,
            }),
        });
        self.ops.push(Op::SetLineDashPattern {
            dash: LineDashPattern::new(0.0, &[1.5, 1.2]),
        });
        self.ops.push(Op::DrawLine {
            line: Line {
                points: vec![
                    LinePoint {
                        p: Point::new(Mm(from_x), Mm(line_y)),
                        bezier: false,
                    },
                    LinePoint {
                        p: Point::new(Mm(PAGE_WIDTH_MM - MARGIN_MM), Mm(line_y)),
                        bezier: false,
                    },
                ],
                is_closed: false,
            },
        });
        self.ops.push(Op::SetLineDashPattern {
            dash: LineDashPattern::solid(),
        });
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.ops.push(Op::EndTextSection);
        self.pages.push(PdfPage::new(
            Mm(PAGE_WIDTH_MM),
            Mm(PAGE_HEIGHT_MM),
            self.ops,
        ));
        let mut warnings = Vec::new();
        self.doc
            .with_pages(self.pages)
            .save(&PdfSaveOptions::default(), &mut warnings)
    }
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let keep = max.saturating_sub(1);
        format!("{}…", s.chars().take(keep).collect::<String>())
    } else {
        s.to_string()
    }
}

/// Plain text of every page, for asserting on generated PDFs in tests.
#[cfg(feature = "test-support")]
pub fn extract_all_text(pdf_bytes: &[u8]) -> String {
    let mut warnings = Vec::new();
    let parsed = PdfDocument::parse(pdf_bytes, &PdfParseOptions::default(), &mut warnings)
        .expect("generated PDF must parse back cleanly");
    parsed
        .extract_text()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Op::SetTextCursor` compiles to the PDF `Td` operator, which is a MOVE-BY, not a
    /// MOVE-TO — every emitted cursor op must be the delta from the previous one.
    /// Simulating that accumulation here (exactly what a real PDF renderer does) and
    /// checking it lands on the intended on-page position is what actually catches a
    /// regression back to absolute coordinates — a text-content-only check would not,
    /// since printpdf's own `extract_text` ignores position entirely.
    #[test]
    fn text_cursor_deltas_accumulate_to_the_intended_on_page_position() {
        let mut doc = SimpleDoc::new("Test");
        doc.bold_line("Title", 14.0);
        doc.line("Line A", 10.0);
        doc.line("Line B", 10.0);
        doc.rule();
        doc.bold_line("Total", 12.0);

        let mut cursor = (0.0f32, 0.0f32);
        let mut visited = Vec::new();
        for op in &doc.ops {
            if let Op::SetTextCursor { pos } = op {
                cursor = (cursor.0 + pos.x.0, cursor.1 + pos.y.0);
                visited.push(cursor);
            }
        }

        assert_eq!(
            visited.len(),
            4,
            "one cursor move per line()/bold_line() call"
        );
        for (x, y) in &visited {
            assert!(
                (0.0..=PAGE_WIDTH_MM * 2.83465).contains(x),
                "x cursor position {} pt landed off the page width",
                x
            );
            assert!(
                (0.0..=PAGE_HEIGHT_MM * 2.83465).contains(y),
                "y cursor position {} pt landed off the page height — this is the exact \
                 bug that made every line after the first invisible",
                y
            );
        }
        // Each successive line must sit strictly below (smaller y than) the one before —
        // proves the cursor is actually descending the page, not stuck or diverging.
        for pair in visited.windows(2) {
            assert!(
                pair[1].1 < pair[0].1,
                "line at {:?} did not sit below the previous line at {:?}",
                pair[1],
                pair[0]
            );
        }
    }

    /// A long dynamic string (bank details, an address) must be split across several
    /// `line()` calls that each fit the page, and — the actual failure mode caught in
    /// this session — every word from the original text must still be present
    /// somewhere; `line()` alone silently ran text off the page edge with no wrap.
    #[test]
    fn wrapped_line_splits_long_text_without_losing_any_of_it() {
        let mut doc = SimpleDoc::new("Test");
        let long_text = "To pay by NEFT/RTGS: Beneficiary Raheja Vistas CHSL, Bank HDFC Bank Ltd, \
             Branch Kanjurmarg Branch, Mumbai, IFSC HDFC0004989, A/c No RVISTAK0302";
        doc.wrapped_line(long_text, 8.5);

        let rows = shown_text(&doc.ops);
        assert!(
            rows.len() > 1,
            "text this long must wrap across more than one line, got {:?}",
            rows
        );

        let usable_width_mm = PAGE_WIDTH_MM - 2.0 * MARGIN_MM;
        let avg_char_width_mm = 8.5 * 0.5 * 0.352778;
        let max_chars = (usable_width_mm / avg_char_width_mm).floor() as usize;
        for row in &rows {
            assert!(
                row.chars().count() <= max_chars,
                "wrapped row {:?} ({} chars) exceeds the estimated {} chars that fit the page width",
                row,
                row.chars().count(),
                max_chars
            );
        }

        let rejoined: String = rows.join(" ");
        for word in long_text.split_whitespace() {
            assert!(
                rejoined.contains(word),
                "word {:?} from the original text is missing from the wrapped output: {:?}",
                word,
                rows
            );
        }
    }

    #[test]
    fn wrapped_line_leaves_short_text_on_one_line() {
        let mut doc = SimpleDoc::new("Test");
        doc.wrapped_line("Short note.", 8.5);
        let rows = shown_text(&doc.ops);
        assert_eq!(rows, vec!["Short note.".to_string()]);
    }

    fn shown_text(ops: &[Op]) -> Vec<String> {
        ops.iter()
            .filter_map(|op| match op {
                Op::ShowText { items } => Some(
                    items
                        .iter()
                        .filter_map(|item| match item {
                            TextItem::Text(t) => Some(t.clone()),
                            _ => None,
                        })
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn wrap_words_splits_a_word_longer_than_a_row_without_losing_characters() {
        let word = "a".repeat(250);
        let rows = SimpleDoc::wrap_words(&format!("short {word} tail"), 100);
        assert!(rows.iter().all(|r| r.chars().count() <= 100), "{rows:?}");
        assert_eq!(rows.join("").replace(' ', ""), format!("short{word}tail"));
    }

    #[test]
    fn wrap_words_splits_multibyte_words_on_character_boundaries() {
        let rows = SimpleDoc::wrap_words(&"नाम".repeat(40), 10);
        assert!(rows.iter().all(|r| r.chars().count() <= 10), "{rows:?}");
        assert_eq!(rows.concat(), "नाम".repeat(40));
    }

    #[test]
    fn wrap_words_never_panics_on_a_zero_width() {
        assert_eq!(SimpleDoc::wrap_words("ab", 0), vec!["a", "b"]);
    }

    #[test]
    fn wrap_words_handles_a_huge_unbroken_token_quickly() {
        let started = std::time::Instant::now();
        let rows = SimpleDoc::wrap_words(&"x".repeat(2_000_000), 100);
        assert_eq!(rows.len(), 20_000);
        assert!(started.elapsed().as_secs() < 2);
    }
}
