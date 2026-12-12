//! HTML in and out: entities read (unescape), text made safe to put in a page (escape,
//! escape_markup), and a source's HTML cut down to plain text with only its italics, sub- and
//! superscripts kept (clean), as Dispatch shows titles and abstracts.

use std::sync::LazyLock;

use regex::Regex;

use crate::support::common;

static EM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<(/?)em>").unwrap());
static REF: LazyLock<fancy_regex::Regex> = LazyLock::new(|| fancy_regex::Regex::new(r"(?i)(?<=[^\d\s])<sup>[\d,–‒-]+</sup>").unwrap());
static KEEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</?(?:i|sub|sup)>").unwrap());
static ANY_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());

/// Entities read: "&amp;" as "&", "&#8217;" as "’".
pub fn unescape(s: &str) -> String {
    htmlize::unescape(s).into_owned()
}

/// Text safe between tags: & < > escaped, quotes left as they are.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Text safe anywhere in a template, attributes too: & < > " ' escaped (as MarkupSafe does,
/// which the pages were first rendered with, so they come out byte for byte the same).
pub fn escape_markup(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

/// Plain text, safe to put in a page, keeping only italics, sub- and superscripts.
pub fn clean(raw: Option<&str>) -> String {
    let text = unescape(raw.unwrap_or(""));
    let text = EM.replace_all(&text, "<${1}i>");
    // reference numbers ("well-being<sup>1</sup>") point to a list that isn't here
    let text = REF.replace_all(&text, "").into_owned();
    let mut out = String::new();
    let mut last = 0;
    for m in KEEP.find_iter(&text) {
        out.push_str(&escape(&ANY_TAG.replace_all(&text[last..m.start()], " ")));
        out.push_str(&m.as_str().to_lowercase());
        last = m.end();
    }
    out.push_str(&escape(&ANY_TAG.replace_all(&text[last..], " ")));
    common::squash(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_keeps_italics_and_chemistry_and_drops_the_rest() {
        assert_eq!(clean(Some("Well-being<sup>1</sup> of <EM>Homo</EM> &amp; <b>H<sub>2</sub>O</b> <a href=x>x</a>")),
                   "Well-being of <i>Homo</i> &amp; H<sub>2</sub>O x");
    }

    #[test]
    fn markup_escapes_quotes_and_text_does_not() {
        let mut out = String::new();
        escape_markup(r#"a "b" & 'c' <d>"#, &mut out);
        assert_eq!(out, "a &#34;b&#34; &amp; &#39;c&#39; &lt;d&gt;");
        assert_eq!(escape(r#""b" & <d>"#), r#""b" &amp; &lt;d&gt;"#);
    }
}
