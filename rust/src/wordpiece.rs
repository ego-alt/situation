//! potion-base-8M's tokenizer: uncased BERT (its tokenizer.json: BertNormalizer with
//! lowercasing and so accents stripped, BertPreTokenizer, WordPiece), written out as the
//! tokenizers library does each step, so a text gets the same pieces without the library.

use std::collections::HashMap;

use unicode_categories::UnicodeCategories;
use unicode_normalization::UnicodeNormalization;

/// The parts of tokenizer.json read: the vocabulary, and enough to know it's this kind.
#[derive(serde::Deserialize)]
struct File {
    normalizer: Normalizer,
    pre_tokenizer: Kind,
    model: ModelFile,
}

#[derive(serde::Deserialize)]
struct Kind {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(serde::Deserialize)]
struct Normalizer {
    #[serde(rename = "type")]
    kind: String,
    clean_text: bool,
    handle_chinese_chars: bool,
    strip_accents: Option<bool>,
    lowercase: bool,
}

#[derive(serde::Deserialize)]
struct ModelFile {
    #[serde(rename = "type")]
    kind: String,
    unk_token: String,
    continuing_subword_prefix: String,
    max_input_chars_per_word: usize,
    vocab: HashMap<String, u32>,
}

pub struct WordPiece {
    vocab: HashMap<String, u32>,
    unk: u32,
    max_chars: usize,
}

fn is_chinese(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x20000..=0x2A6DF | 0x2A700..=0x2B73F | 0x2B740..=0x2B81F
        | 0x2B920..=0x2CEAF | 0xF900..=0xFAFF | 0x2F800..=0x2FA1F)
}

/// BertNormalizer: control characters out, whitespace as spaces, CJK characters set apart,
/// accents stripped (NFD, then the non-spacing marks dropped), lower case (char by char).
fn normalize(text: &str) -> String {
    let mut spaced = String::with_capacity(text.len());
    for c in text.chars() {
        let control = !matches!(c, '\t' | '\n' | '\r') && c.is_other();
        if c == '\0' || c == '\u{fffd}' || control {
            continue;
        }
        if matches!(c, '\t' | '\n' | '\r') || c.is_whitespace() {
            spaced.push(' ');
        } else if is_chinese(c) {
            spaced.push(' ');
            spaced.push(c);
            spaced.push(' ');
        } else {
            spaced.push(c);
        }
    }
    spaced.nfd().filter(|c| !c.is_mark_nonspacing()).flat_map(char::to_lowercase).collect()
}

fn is_punctuation(c: char) -> bool {
    c.is_ascii_punctuation() || c.is_punctuation()
}

/// BertPreTokenizer: words split on whitespace, each punctuation mark a word of its own.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(char::is_whitespace).filter(|w| !w.is_empty()).flat_map(|w| {
        let mut out = vec![];
        let mut start = 0;
        for (i, c) in w.char_indices() {
            if is_punctuation(c) {
                if start < i {
                    out.push(&w[start..i]);
                }
                out.push(&w[i..i + c.len_utf8()]);
                start = i + c.len_utf8();
            }
        }
        if start < w.len() {
            out.push(&w[start..]);
        }
        out
    })
}

impl WordPiece {
    /// From a tokenizer.json of this shape; None for any other.
    pub fn load(path: &std::path::Path) -> Option<WordPiece> {
        let t: File = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let n = &t.normalizer;
        let fits = t.model.kind == "WordPiece" && t.model.continuing_subword_prefix == "##" && n.kind == "BertNormalizer"
            && n.lowercase && n.strip_accents.is_none() && n.clean_text && n.handle_chinese_chars
            && t.pre_tokenizer.kind == "BertPreTokenizer";
        if !fits {
            return None;
        }
        let unk = *t.model.vocab.get(&t.model.unk_token)?;
        Some(WordPiece { vocab: t.model.vocab, unk, max_chars: t.model.max_input_chars_per_word })
    }

    pub fn unk(&self) -> u32 {
        self.unk
    }

    /// The pieces' ids, as tokenizers' encode(text, add_special_tokens=False) gives them.
    pub fn ids(&self, text: &str) -> Vec<u32> {
        let mut out = vec![];
        let mut piece = String::new();
        for word in words(&normalize(text)) {
            if word.chars().count() > self.max_chars {
                out.push(self.unk);
                continue;
            }
            let first = out.len();
            let mut start = 0;
            while start < word.len() {
                let mut end = word.len();
                let mut found = None;
                while start < end {
                    piece.clear();
                    if start > 0 {
                        piece.push_str("##");
                    }
                    piece.push_str(&word[start..end]);
                    if let Some(&id) = self.vocab.get(&piece) {
                        found = Some(id);
                        break;
                    }
                    end -= word[..end].chars().next_back().map_or(1, char::len_utf8);
                }
                match found {
                    Some(id) => {
                        out.push(id);
                        start = end;
                    }
                    None => {
                        out.truncate(first);
                        out.push(self.unk);
                        break;
                    }
                }
            }
        }
        out
    }
}
