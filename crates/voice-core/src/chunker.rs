//! Streaming sentence chunker.
//!
//! Feed LLM tokens with [`SentenceChunker::push`]; it returns complete, speakable sentences as
//! soon as their boundary is known. Markdown (headings, emphasis, inline code, links, bullets,
//! numbered lists, block quotes, tables, rules) is stripped, fenced code blocks are skipped and
//! bare URLs are replaced with a short phrase. Abbreviations ("Dr.", "e.g.", initials) and
//! decimals ("3.14") do not end a sentence.

/// Words that end with a period but do not end a sentence (lower-case, without the final dot).
const ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "e.g", "i.e", "eg", "ie",
    "approx", "no", "fig", "inc", "ltd", "co", "corp", "dept", "est", "jan", "feb", "mar", "apr",
    "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "mt", "ft", "u.s", "a.m", "p.m", "cf",
    "al", "vol", "ca", "nr", "bl.a", "t.ex", "d.v.s", "ex",
];

#[derive(Debug, Clone)]
pub struct ChunkerOptions {
    /// Force a break (at a comma or space) once this many characters are pending without a
    /// sentence boundary, so TTS can start early on very long sentences.
    pub max_chars: usize,
    /// Spoken replacement for bare URLs.
    pub url_placeholder: String,
    /// Optional phrase spoken in place of a fenced code block.
    pub code_placeholder: Option<String>,
}

impl Default for ChunkerOptions {
    fn default() -> Self {
        ChunkerOptions {
            max_chars: 240,
            url_placeholder: "a link".into(),
            code_placeholder: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SentenceChunker {
    opts: ChunkerOptions,
    line: String,
    in_code: bool,
    /// Bytes of the cleaned current line that were already emitted.
    emitted: usize,
}

impl SentenceChunker {
    pub fn new() -> Self {
        Self::with_options(ChunkerOptions::default())
    }

    pub fn with_options(opts: ChunkerOptions) -> Self {
        SentenceChunker {
            opts,
            line: String::new(),
            in_code: false,
            emitted: 0,
        }
    }

    /// Drops all buffered text (barge-in).
    pub fn reset(&mut self) {
        self.line.clear();
        self.in_code = false;
        self.emitted = 0;
    }

    /// Feeds a token; returns sentences that are complete.
    pub fn push(&mut self, token: &str) -> Vec<String> {
        let mut out = Vec::new();
        for c in token.chars() {
            if c == '\n' {
                self.end_line(&mut out);
            } else if c != '\r' {
                self.line.push(c);
            }
        }
        self.scan_partial(&mut out);
        out
    }

    /// Flushes whatever is left at the end of the stream.
    pub fn finish(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.line.is_empty() {
            self.end_line(&mut out);
        }
        self.in_code = false;
        out
    }

    fn is_fence(line: &str) -> bool {
        let t = line.trim_start();
        t.starts_with("```") || t.starts_with("~~~")
    }

    fn end_line(&mut self, out: &mut Vec<String>) {
        let line = std::mem::take(&mut self.line);
        let emitted = std::mem::replace(&mut self.emitted, 0);
        if Self::is_fence(&line) {
            if !self.in_code {
                if let Some(p) = &self.opts.code_placeholder {
                    push_sentence(out, p);
                }
            }
            self.in_code = !self.in_code;
            return;
        }
        if self.in_code {
            return;
        }
        let cleaned = clean_line(&line, &self.opts);
        let start = clamp_boundary(&cleaned, emitted);
        let rest = &cleaned[start..];
        let mut pos = 0;
        for end in find_boundaries(rest, true) {
            push_sentence(out, &rest[pos..end]);
            pos = end;
        }
        push_sentence(out, &rest[pos..]);
    }

    fn scan_partial(&mut self, out: &mut Vec<String>) {
        if self.in_code || self.line.is_empty() {
            return;
        }
        let t = self.line.trim_start();
        // Possible fence or table row: wait for the full line.
        if t.is_empty()
            || "```".starts_with(t)
            || "~~~".starts_with(t)
            || Self::is_fence(t)
            || t.starts_with('|')
        {
            return;
        }
        let cleaned = clean_line(&self.line, &self.opts);
        let start = clamp_boundary(&cleaned, self.emitted);
        let rest = &cleaned[start..];
        let mut pos = 0;
        for end in find_boundaries(rest, false) {
            push_sentence(out, &rest[pos..end]);
            pos = end;
        }
        // Long run without a boundary: break at the last comma / space.
        let pending = &rest[pos..];
        if pending.chars().count() > self.opts.max_chars {
            let cut = pending
                .rfind([',', ';', ':'])
                .map(|i| i + 1)
                .or_else(|| pending.trim_end().rfind(' '))
                .filter(|&i| i > 0);
            if let Some(cut) = cut {
                push_sentence(out, &pending[..cut]);
                pos += cut;
            }
        }
        self.emitted = start + pos;
    }
}

fn clamp_boundary(s: &str, mut i: usize) -> usize {
    if i > s.len() {
        return s.len();
    }
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn push_sentence(out: &mut Vec<String>, s: &str) {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().any(|c| c.is_alphanumeric()) {
        out.push(collapsed);
    }
}

fn is_terminal(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…' | '。' | '！' | '？')
}

fn is_closer(c: char) -> bool {
    matches!(c, '"' | '\'' | ')' | ']' | '”' | '’' | '»')
}

/// Byte offsets just after each sentence end in `s`. When `at_end` is false a boundary needs a
/// following whitespace character (we can't know yet whether "3." continues as "3.14").
fn find_boundaries(s: &str, at_end: bool) -> Vec<usize> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (_, c) = chars[i];
        if !is_terminal(c) {
            i += 1;
            continue;
        }
        // Swallow runs like "?!" / "..." and closing quotes / brackets.
        let mut j = i + 1;
        while j < chars.len() && (is_terminal(chars[j].1) || is_closer(chars[j].1)) {
            j += 1;
        }
        let end_byte = if j < chars.len() { chars[j].0 } else { s.len() };
        let followed_by_space = j < chars.len() && chars[j].1.is_whitespace();
        let cjk = matches!(c, '。' | '！' | '？');
        if !(followed_by_space || cjk || (at_end && j == chars.len())) {
            i = j;
            continue;
        }
        if c == '.' && j == i + 1 && is_abbreviation(&s[..chars[i].0]) {
            i = j;
            continue;
        }
        if end_byte < s.len() || at_end || cjk {
            out.push(end_byte);
        }
        i = j;
    }
    // A boundary at the very end is only certain at end of line.
    if !at_end {
        out.retain(|&b| b < s.len() || s.ends_with(['。', '！', '？']));
    }
    out
}

fn is_abbreviation(before: &str) -> bool {
    let word = before
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("");
    let w = word
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    if w.is_empty() {
        return false;
    }
    // Single letter initials: "J. R. R. Tolkien"
    if w.chars().count() == 1 && w.chars().all(|c| c.is_alphabetic()) {
        return true;
    }
    ABBREVIATIONS.contains(&w.as_str())
}

/// Strips line-level and inline Markdown from one line.
pub fn clean_line(line: &str, opts: &ChunkerOptions) -> String {
    let mut t = line.trim_start();
    // Horizontal rules.
    let compact: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
    {
        return String::new();
    }
    // Tables.
    if t.starts_with('|') {
        if compact.chars().all(|c| matches!(c, '|' | '-' | ':')) {
            return String::new();
        }
        let cells: Vec<String> = t
            .split('|')
            .map(|c| clean_inline(c.trim(), opts))
            .filter(|c| !c.is_empty())
            .collect();
        return cells.join(", ");
    }
    // Block quotes (possibly nested).
    while let Some(r) = t.strip_prefix('>') {
        t = r.trim_start();
    }
    // Headings.
    if t.starts_with('#') {
        let r = t.trim_start_matches('#');
        if r.is_empty() || r.starts_with(' ') {
            t = r.trim_start();
        }
    }
    // Bullets.
    for b in ["- ", "* ", "+ ", "• "] {
        if let Some(r) = t.strip_prefix(b) {
            t = r.trim_start();
            break;
        }
    }
    // Ordered lists "1. " / "1) ".
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 4 {
        let r = &t[digits..];
        if let Some(r2) = r.strip_prefix(". ").or_else(|| r.strip_prefix(") ")) {
            t = r2.trim_start();
        }
    }
    // Task list checkboxes.
    for b in ["[ ] ", "[x] ", "[X] "] {
        if let Some(r) = t.strip_prefix(b) {
            t = r;
            break;
        }
    }
    clean_inline(t, opts)
}

/// Strips inline Markdown: emphasis, code spans, links, images, HTML tags and bare URLs.
pub fn clean_inline(s: &str, opts: &ChunkerOptions) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '!' if chars.get(i + 1) == Some(&'[') => {
                // Image: keep alt text.
                i += 1;
            }
            '[' => {
                // Link: [text](url) -> text
                if let Some(close) = find_from(&chars, i + 1, ']') {
                    if chars.get(close + 1) == Some(&'(') {
                        if let Some(paren) = find_from(&chars, close + 2, ')') {
                            out.push_str(&clean_inline(
                                &chars[i + 1..close].iter().collect::<String>(),
                                opts,
                            ));
                            i = paren + 1;
                            continue;
                        }
                    }
                }
                out.push(c);
                i += 1;
            }
            '`' | '*' | '~' => i += 1,
            '_' => {
                let prev_word = i > 0 && chars[i - 1].is_alphanumeric();
                let next_word = chars.get(i + 1).is_some_and(|c| c.is_alphanumeric());
                if prev_word && next_word {
                    out.push('_');
                }
                i += 1;
            }
            '<' => {
                // HTML tag like <br>, </b>, <span class="x">
                let is_tag = chars
                    .get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == '/');
                match (is_tag, find_from(&chars, i + 1, '>')) {
                    (true, Some(close)) => {
                        out.push(' ');
                        i = close + 1;
                    }
                    _ => {
                        out.push(c);
                        i += 1;
                    }
                }
            }
            'h' if starts_with_at(&chars, i, "http://")
                || starts_with_at(&chars, i, "https://") =>
            {
                let mut j = i;
                while j < chars.len() && !chars[j].is_whitespace() {
                    j += 1;
                }
                // Keep trailing sentence punctuation outside the URL.
                let mut k = j;
                while k > i && matches!(chars[k - 1], '.' | ',' | '!' | '?' | ')' | ';' | ':') {
                    k -= 1;
                }
                out.push_str(&opts.url_placeholder);
                out.extend(&chars[k..j]);
                i = j;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn find_from(chars: &[char], from: usize, needle: char) -> Option<usize> {
    chars
        .iter()
        .skip(from)
        .position(|&c| c == needle)
        .map(|p| p + from)
}

fn starts_with_at(chars: &[char], i: usize, pat: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    chars.len() >= i + p.len() && chars[i..i + p.len()] == p[..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(tokens: &[&str]) -> Vec<String> {
        let mut c = SentenceChunker::new();
        let mut out = Vec::new();
        for t in tokens {
            out.extend(c.push(t));
        }
        out.extend(c.finish());
        out
    }

    fn run_chars(text: &str) -> Vec<String> {
        let toks: Vec<String> = text.chars().map(|c| c.to_string()).collect();
        let refs: Vec<&str> = toks.iter().map(|s| s.as_str()).collect();
        run(&refs)
    }

    #[test]
    fn basic_sentences() {
        assert_eq!(
            run(&["Hello there. How are", " you? I'm fine!"]),
            vec!["Hello there.", "How are you?", "I'm fine!"]
        );
    }

    #[test]
    fn emits_as_soon_as_boundary_is_known() {
        let mut c = SentenceChunker::new();
        assert!(c.push("Hello there.").is_empty(), "needs lookahead");
        assert_eq!(c.push(" Next"), vec!["Hello there."]);
        assert!(c.push(" part").is_empty());
        assert_eq!(c.finish(), vec!["Next part"]);
    }

    #[test]
    fn abbreviations_and_decimals() {
        assert_eq!(
            run_chars("Dr. Smith paid $3.50 for e.g. apples. Then he left."),
            vec!["Dr. Smith paid $3.50 for e.g. apples.", "Then he left."]
        );
        assert_eq!(
            run_chars("J. R. R. Tolkien wrote it. Yes."),
            vec!["J. R. R. Tolkien wrote it.", "Yes."]
        );
        assert_eq!(
            run_chars("Pi is 3.14159. Right?"),
            vec!["Pi is 3.14159.", "Right?"]
        );
    }

    #[test]
    fn ellipsis_and_quotes() {
        assert_eq!(
            run_chars("Wait... what?! He said \"no.\" Okay."),
            vec!["Wait...", "what?!", "He said \"no.\"", "Okay."]
        );
    }

    #[test]
    fn strips_markdown() {
        let md = "# Title\n\nSome **bold** and *italic* and `code` text.\n- first item\n- second _item_\n1. numbered one\n> quoted words\n";
        assert_eq!(
            run_chars(md),
            vec![
                "Title",
                "Some bold and italic and code text.",
                "first item",
                "second item",
                "numbered one",
                "quoted words"
            ]
        );
    }

    #[test]
    fn skips_code_blocks() {
        let md = "Here is code:\n```rust\nfn main() { println!(\"hi. there.\"); }\n```\nDone.";
        assert_eq!(run_chars(md), vec!["Here is code:", "Done."]);
        let mut c = SentenceChunker::with_options(ChunkerOptions {
            code_placeholder: Some("Code omitted.".into()),
            ..Default::default()
        });
        let mut out = c.push(md);
        out.extend(c.finish());
        assert_eq!(out, vec!["Here is code:", "Code omitted.", "Done."]);
    }

    #[test]
    fn links_urls_tables_rules() {
        assert_eq!(
            run(&["See [the docs](https://x.y/z). Or https://example.com/a?b=c. Bye."]),
            vec!["See the docs.", "Or a link.", "Bye."]
        );
        assert_eq!(
            run(&["| Name | Age |\n|---|---|\n| Bob | 3 |\n---\nEnd."]),
            vec!["Name, Age", "Bob, 3", "End."]
        );
    }

    #[test]
    fn snake_case_and_html() {
        assert_eq!(
            run(&["Use my_var here.<br>Next."]),
            vec!["Use my_var here.", "Next."]
        );
    }

    #[test]
    fn long_run_is_split() {
        let mut c = SentenceChunker::with_options(ChunkerOptions {
            max_chars: 30,
            ..Default::default()
        });
        let out = c.push("this is a very long clause, which never ends and keeps going on and on");
        assert_eq!(out, vec!["this is a very long clause,"]);
        assert_eq!(
            c.finish(),
            vec!["which never ends and keeps going on and on"]
        );
    }

    #[test]
    fn reset_drops_pending() {
        let mut c = SentenceChunker::new();
        c.push("Half a sent");
        c.reset();
        assert!(c.finish().is_empty());
    }

    #[test]
    fn token_split_inside_markdown() {
        assert_eq!(
            run(&["**Bo", "ld** start", ". `x", "y` end."]),
            vec!["Bold start.", "xy end."]
        );
    }

    #[test]
    fn cjk_terminal() {
        assert_eq!(run(&["你好。", "再见！"]), vec!["你好。", "再见！"]);
    }

    #[test]
    fn whitespace_only_and_punctuation_only_dropped() {
        assert!(run(&["   \n\n --- \n ..."]).is_empty());
    }
}
