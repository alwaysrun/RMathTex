//! Markdown document mode: verbatim prose interleaved with formulas.
//!
//! The editor stays formula-centric. This module only runs when
//! [`crate::model::normalize_source`] sees prose outside the math delimiters;
//! the prose is then kept byte for byte (Markdown emphasis, links and headings
//! are not interpreted, only the delimiters are removed).
//!
//! Supported math delimiters match the single-formula normalizer:
//! `$…$`, `$$…$$`, `\(…\)`, `\[…\]` and the GitHub `math` fence. A display
//! formula becomes a paragraph of its own, so [`Document`] has a single block
//! shape: a paragraph is a `Vec<Inline>`.

/// One inline element of a paragraph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    /// Verbatim prose; soft line breaks were folded into a single space.
    Text(String),
    /// Formula extracted from a delimiter pair.
    Math {
        /// LaTeX body without delimiters.
        latex: String,
        /// `true` for display math, which owns its own paragraph.
        display: bool,
    },
}

/// A Markdown document split into paragraphs of prose and formulas.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    /// Paragraphs in source order.
    pub blocks: Vec<Vec<Inline>>,
}

impl Document {
    /// Number of formulas; used by the status bar and the export prechecks.
    #[must_use]
    pub fn formula_count(&self) -> usize {
        self.blocks
            .iter()
            .flatten()
            .filter(|inline| matches!(inline, Inline::Math { .. }))
            .count()
    }

    /// Whether every prose run is natural language rather than LaTeX.
    ///
    /// A strong LaTeX marker outside the math delimiters means the input is a
    /// formula that merely contains `$` (for example `\text{单价 $5$}`), so it
    /// must stay in the single-formula pipeline instead of becoming a document.
    /// Latin text runs that start or end with an arithmetic operator are treated
    /// the same way, and at least one CJK character or two-letter Latin word is
    /// required, which keeps fragments such as `\[x\] + y` in formula mode while
    /// Chinese prose may still contain `=` outside the delimiters.
    #[must_use]
    pub fn prose_is_plain(&self) -> bool {
        let mut natural_words = false;
        for inline in self.blocks.iter().flatten() {
            let Inline::Text(text) = inline else {
                continue;
            };
            if text.chars().any(is_latex_marker) {
                return false;
            }
            if has_operator_boundary(text) && !contains_cjk(text) {
                return false;
            }
            natural_words |= has_natural_word(text);
        }
        natural_words
    }
}

/// Structural characters that only appear in LaTeX, not in natural prose.
fn is_latex_marker(character: char) -> bool {
    matches!(character, '\\' | '{' | '}' | '^' | '_' | '&')
}

/// A text run touching a math operator on either edge continues a formula.
fn has_operator_boundary(text: &str) -> bool {
    let trimmed = text.trim();
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    let last = trimmed.chars().next_back().unwrap_or(first);
    is_math_operator(first) || is_math_operator(last)
}

fn is_math_operator(character: char) -> bool {
    matches!(character, '+' | '-' | '*' | '/' | '=' | '<' | '>')
}

fn contains_cjk(text: &str) -> bool {
    text.chars().any(contains_cjk_char)
}

/// Detects a prose word; a single CJK character already counts.
fn has_natural_word(text: &str) -> bool {
    let mut run = 0usize;
    for character in text.chars() {
        if contains_cjk_char(character) {
            return true;
        }
        if character.is_alphabetic() {
            run += 1;
            if run >= 2 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn contains_cjk_char(character: char) -> bool {
    matches!(character as u32,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F)
}

/// Removes complete math delimiter pairs, keeping their bodies verbatim.
///
/// The single-formula path uses this when a LaTeX source wraps only fragments
/// in `$…$` (for example `x^2 + $y^2$`): the delimiters are noise there, so
/// stripping them restores one continuous formula. Returns `None` when no pair
/// was removed, and leaves `\$` escapes and currency-like single `$` alone.
#[must_use]
pub fn strip_delimiters(text: &str) -> Option<String> {
    let mut output = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut changed = false;
    while index < text.len() {
        let rest = &text[index..];
        if rest.starts_with("\\$") {
            output.push_str("\\$");
            index += 2;
            continue;
        }
        if rest.starts_with("$$") {
            if let Some(end) = find_unescaped(text, index + 2, "$$") {
                output.push_str(&text[index + 2..end]);
                index = end + 2;
                changed = true;
                continue;
            }
        }
        if rest.starts_with("\\(") {
            if let Some(end) = find_unescaped(text, index + 2, "\\)") {
                output.push_str(&text[index + 2..end]);
                index = end + 2;
                changed = true;
                continue;
            }
        }
        if rest.starts_with("\\[") {
            if let Some(end) = find_unescaped(text, index + 2, "\\]") {
                output.push_str(&text[index + 2..end]);
                index = end + 2;
                changed = true;
                continue;
            }
        }
        if rest.starts_with('$') {
            if let Some((_, close)) = find_inline_dollar(text, index) {
                output.push_str(&text[index + 1..close]);
                index = close + 1;
                changed = true;
                continue;
            }
        }
        let character = rest
            .chars()
            .next()
            .expect("index always lands on a char boundary");
        output.push(character);
        index += character.len_utf8();
    }
    changed.then(|| output.trim().to_owned())
}

/// Splits `text` into a document, or returns `None` when it is not one.
///
/// `None` means the input has no complete math delimiter pair, or has no prose
/// outside the pairs; such input stays in the single-formula pipeline.
#[must_use]
pub fn parse(text: &str) -> Option<Document> {
    let mut builder = Builder::default();
    let mut index = 0usize;
    while index < text.len() {
        if is_line_start(text, index) {
            if let Some((latex, next)) = parse_math_fence(text, index) {
                builder.end_display_math(latex);
                index = next;
                continue;
            }
        }
        match text.as_bytes()[index] {
            b'\\' => index = parse_backslash(text, index, &mut builder),
            b'$' => index = parse_dollar(text, index, &mut builder),
            b'\n' => index = parse_newline(text, index, &mut builder),
            _ => {
                let character = text[index..]
                    .chars()
                    .next()
                    .expect("index always lands on a char boundary");
                builder.push_char(character);
                index += character.len_utf8();
            }
        }
    }
    builder.finish()
}

/// Accumulates paragraphs while the parser walks the source once.
#[derive(Default)]
struct Builder {
    blocks: Vec<Vec<Inline>>,
    current: Vec<Inline>,
    text: String,
    formulas: usize,
    prose: bool,
}

impl Builder {
    fn push_char(&mut self, character: char) {
        self.text.push(character);
    }

    fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// Moves the pending text buffer into the current paragraph.
    fn flush_text(&mut self) {
        if self.text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text);
        if text.chars().any(|character| !character.is_whitespace()) {
            self.prose = true;
        }
        self.current.push(Inline::Text(text));
    }

    fn push_math(&mut self, latex: String, display: bool) {
        if latex.is_empty() {
            return;
        }
        self.flush_text();
        self.formulas += 1;
        self.current.push(Inline::Math { latex, display });
    }

    fn end_paragraph(&mut self) {
        self.flush_text();
        if self.current.is_empty() {
            return;
        }
        trim_paragraph_edges(&mut self.current);
        self.blocks.push(std::mem::take(&mut self.current));
    }

    /// A display formula closes the running paragraph and then owns one.
    fn end_display_math(&mut self, latex: String) {
        self.flush_text();
        self.end_paragraph();
        if latex.is_empty() {
            return;
        }
        self.formulas += 1;
        self.blocks.push(vec![Inline::Math {
            latex,
            display: true,
        }]);
    }

    fn finish(mut self) -> Option<Document> {
        self.end_paragraph();
        (self.formulas > 0 && self.prose).then(|| Document {
            blocks: self.blocks,
        })
    }
}

/// Removes the whitespace a Markdown paragraph does not display.
fn trim_paragraph_edges(inlines: &mut Vec<Inline>) {
    if let Some(Inline::Text(first)) = inlines.first_mut() {
        *first = first.trim_start().to_owned();
    }
    if let Some(Inline::Text(last)) = inlines.last_mut() {
        *last = last.trim_end().to_owned();
    }
    inlines.retain(|inline| !matches!(inline, Inline::Text(text) if text.is_empty()));
}

fn is_line_start(text: &str, index: usize) -> bool {
    index == 0 || text.as_bytes().get(index - 1) == Some(&b'\n')
}

/// Parses a GitHub math fence that starts at `start`.
fn parse_math_fence(text: &str, start: usize) -> Option<(String, usize)> {
    const OPENER: &str = "```math";
    let after = text.get(start + OPENER.len()..)?;
    if !after.starts_with('\n') {
        return None;
    }
    let opener_end = after.find('\n')?;
    let content_start = start + OPENER.len() + opener_end + 1;
    let rest = &text[content_start..];
    let (content, end) = if let Some(offset) = rest.find("\n```") {
        (&rest[..offset], content_start + offset + 1 + 3)
    } else if rest.starts_with("```") {
        ("", content_start + 3)
    } else {
        return None;
    };
    Some((content.trim().to_owned(), end))
}

/// Handles the backslash escapes that carry a math delimiter.
fn parse_backslash(text: &str, index: usize, builder: &mut Builder) -> usize {
    let Some(next) = text.as_bytes().get(index + 1) else {
        builder.push_char('\\');
        return index + 1;
    };
    match next {
        b'(' => close_macro(text, index, "\\(", "\\)", false, builder),
        b'[' => close_macro(text, index, "\\[", "\\]", true, builder),
        b'$' => {
            builder.push_char('$');
            index + 2
        }
        b'\\' => {
            builder.push_str("\\\\");
            index + 2
        }
        _ => {
            builder.push_char('\\');
            let character = text[index + 1..]
                .chars()
                .next()
                .expect("backslash is followed by a char");
            builder.push_char(character);
            index + 1 + character.len_utf8()
        }
    }
}

/// Matches `\(…\)` / `\[…\]`; an unclosed opener is copied literally.
fn close_macro(
    text: &str,
    start: usize,
    opener: &str,
    closer: &str,
    display: bool,
    builder: &mut Builder,
) -> usize {
    let from = start + opener.len();
    match find_unescaped(text, from, closer) {
        Some(end) => {
            let latex = text[from..end].trim().to_owned();
            if latex.is_empty() {
                builder.push_str(&text[start..end + closer.len()]);
                end + closer.len()
            } else {
                builder.push_math(latex, display);
                end + closer.len()
            }
        }
        None => {
            builder.push_str(opener);
            from
        }
    }
}

/// Handles `$` and `$$` at `index`.
fn parse_dollar(text: &str, index: usize, builder: &mut Builder) -> usize {
    if text[index..].starts_with("$$") {
        return parse_display_dollar(text, index, builder);
    }
    if let Some((latex, close)) = find_inline_dollar(text, index) {
        builder.push_math(latex, false);
        return close + 1;
    }
    builder.push_char('$');
    index + 1
}

/// Handles a `$$…$$` display pair, which may span several lines.
fn parse_display_dollar(text: &str, index: usize, builder: &mut Builder) -> usize {
    let from = index + 2;
    if let Some(end) = find_unescaped(text, from, "$$") {
        let latex = text[from..end].trim().to_owned();
        if latex.is_empty() {
            builder.push_str(&text[index..end + 2]);
            end + 2
        } else {
            builder.end_display_math(latex);
            end + 2
        }
    } else {
        builder.push_str("$$");
        from
    }
}

/// Finds a closing `$` that satisfies the inline delimiter rules.
///
/// The opening `$` must not be followed by whitespace, the closing `$` must not
/// be preceded by whitespace and must not be followed by a digit, and the span
/// cannot cross a line break. Currency such as `$10 and $5` therefore stays
/// prose.
fn find_inline_dollar(text: &str, open: usize) -> Option<(String, usize)> {
    let content_start = open + 1;
    let first = text[content_start..].chars().next()?;
    if first.is_whitespace() {
        return None;
    }
    let close = scan_dollar_close(text, content_start)?;
    let previous = text[..close].chars().next_back()?;
    if previous.is_whitespace() {
        return None;
    }
    if text[close + 1..]
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
    {
        return None;
    }
    let latex = text[content_start..close].trim().to_owned();
    (!latex.is_empty()).then_some((latex, close))
}

/// Returns the byte offset of the next unescaped `$`, stopping at a newline.
fn scan_dollar_close(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = from;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'$' => return Some(index),
            b'\n' => return None,
            _ => index += 1,
        }
    }
    None
}

/// Finds the next unescaped occurrence of `needle` at or after `from`.
fn find_unescaped(text: &str, from: usize, needle: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = from;
    while index < bytes.len() {
        if text[index..].starts_with(needle) {
            return Some(index);
        }
        if bytes[index] == b'\\' {
            index += 1;
            if let Some(escaped) = text[index..].chars().next() {
                index += escaped.len_utf8();
            }
            continue;
        }
        index += 1;
    }
    None
}

/// Ends the paragraph on a blank line; a soft break becomes one space.
fn parse_newline(text: &str, index: usize, builder: &mut Builder) -> usize {
    let after = index + 1;
    let line_end = text[after..]
        .find('\n')
        .map_or(text.len(), |offset| after + offset);
    if text[after..line_end].trim().is_empty() {
        builder.end_paragraph();
        (line_end + 1).min(text.len())
    } else {
        builder.push_char(' ');
        after
    }
}

#[cfg(test)]
mod tests {
    use super::{parse, Inline};

    fn texts(document: &super::Document) -> Vec<&str> {
        document
            .blocks
            .iter()
            .flatten()
            .filter_map(|inline| match inline {
                Inline::Text(text) => Some(text.as_str()),
                Inline::Math { .. } => None,
            })
            .collect()
    }

    #[test]
    fn splits_prose_and_two_inline_formulas() {
        let document = parse(
            r"且函数 $y = 3\sin(2x + \varphi)$ 在区间 $[-\frac{\pi}{4}, \frac{\pi}{6}]$ 上是单调函数",
        )
        .expect("document mode");
        assert_eq!(document.formula_count(), 2);
        assert_eq!(
            texts(&document),
            vec!["且函数 ", " 在区间 ", " 上是单调函数"]
        );
    }

    #[test]
    fn display_math_owns_its_paragraph() {
        let document = parse("前文\n\n$$x^2$$\n\n后文").expect("document mode");
        assert_eq!(document.blocks.len(), 3);
        assert!(matches!(
            document.blocks[1][0],
            Inline::Math { display: true, .. }
        ));
    }

    #[test]
    fn currency_stays_prose() {
        assert!(parse("价格 $10 和 $5").is_none());
        assert!(parse("$10 and \\$5").is_none());
    }

    #[test]
    fn single_formula_is_not_a_document() {
        assert!(parse("$x^2$").is_none());
        assert!(parse("$$x^2$$").is_none());
    }

    #[test]
    fn math_fence_is_display_math() {
        let document = parse("说明\n```math\nx^2\n```\n结尾").expect("document mode");
        assert_eq!(document.formula_count(), 1);
        assert!(matches!(
            document.blocks[1][0],
            Inline::Math { display: true, .. }
        ));
    }

    #[test]
    fn soft_breaks_fold_into_spaces() {
        let document = parse("第一行\n第二行 $x$").expect("document mode");
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(texts(&document), vec!["第一行 第二行 "]);
    }

    #[test]
    fn latex_fragments_are_not_plain_prose() {
        let formula = parse(r"\text{价格 $5$}").expect("has a math pair");
        assert!(!formula.prose_is_plain());
        let prose = parse("价格 $5$ 元").expect("document mode");
        assert!(prose.prose_is_plain());
    }

    #[test]
    fn strip_delimiters_removes_complete_pairs() {
        assert_eq!(
            super::strip_delimiters(r"x^2 + $y^2$").as_deref(),
            Some("x^2 + y^2")
        );
        assert_eq!(
            super::strip_delimiters(r"\[x\] + y").as_deref(),
            Some("x + y")
        );
        assert!(super::strip_delimiters(r"$10 and \$5").is_none());
    }
}
