//! What a headline means, as a vector (embed.py): potion-base-8M, a static embedding
//! model. Each word piece has a vector and a text is the mean of its pieces', so it's a
//! lookup and an average. The vectors are mapped from the file, not copied in.

use std::sync::LazyLock;

use memmap2::Mmap;
use tokenizers::Tokenizer;

use crate::paths;

pub struct Model {
    tokenizer: Tokenizer,
    map: Mmap,
    start: usize,
    rows: usize,
    pub dim: usize,
    unk: Option<u32>,
}

static MODEL: LazyLock<Option<Model>> = LazyLock::new(|| {
    if std::env::var("EMBED").is_ok_and(|v| v == "0") {
        return None;
    }
    let dir = paths::embed();
    let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).ok()?;
    let file = std::fs::File::open(dir.join("model.safetensors")).ok()?;
    // SAFETY: the model file is read-only and not changed while the app runs.
    let map = unsafe { Mmap::map(&file) }.ok()?;
    let size = u64::from_le_bytes(map[..8].try_into().ok()?) as usize;
    let header: serde_json::Value = serde_json::from_slice(&map[8..8 + size]).ok()?;
    let (_, info) = header.as_object()?.iter().find(|(k, _)| *k != "__metadata__")?;
    if info["dtype"] != "F32" {
        return None; // the deployed model is F32; F16 would need converting
    }
    let shape: Vec<usize> = info["shape"].as_array()?.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect();
    let offset = info["data_offsets"][0].as_u64()? as usize;
    let unk = tokenizer.token_to_id("[UNK]");
    Some(Model { tokenizer, map, start: 8 + size + offset, rows: shape[0], dim: shape[1], unk })
});

pub fn available() -> bool {
    MODEL.is_some()
}

impl Model {
    /// Row i's numbers (safetensors stores little-endian f32, not necessarily aligned).
    fn row(&self, i: usize) -> impl Iterator<Item = f32> + '_ {
        let at = self.start + i * self.dim * 4;
        self.map[at..at + self.dim * 4].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b))
    }
}

/// One unit-length vector per text, or None without the model. A text with no known
/// pieces gets zeros. As numpy does it: the pieces' rows summed in f32 in order, divided
/// by their count, then divided by the f32 norm.
pub fn encode(texts: &[String]) -> Option<Vec<Vec<f32>>> {
    let model = MODEL.as_ref()?;
    let encodings = model.tokenizer.encode_batch(texts.to_vec(), false).ok()?;
    Some(
        encodings
            .iter()
            .map(|enc| {
                let ids: Vec<usize> =
                    enc.get_ids().iter().filter(|&&i| Some(i) != model.unk).map(|&i| i as usize).filter(|&i| i < model.rows).collect();
                let mut v = vec![0f32; model.dim];
                if !ids.is_empty() {
                    for &i in &ids {
                        for (acc, x) in v.iter_mut().zip(model.row(i)) {
                            *acc += x;
                        }
                    }
                    let n = ids.len() as f32;
                    for x in &mut v {
                        *x /= n;
                    }
                }
                unit(v)
            })
            .collect(),
    )
}

/// v / ‖v‖ in f32, or v itself when it's zero.
pub fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n != 0.0 {
        for x in &mut v {
            *x /= n;
        }
    }
    v
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// What gets embedded: the headline and the start of the summary.
pub fn text(title: &str, summary: &str) -> String {
    format!("{title}. {}", crate::py::first_words(summary, 40))
}
