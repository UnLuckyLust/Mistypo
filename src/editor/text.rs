use regex::Regex;
use std::{
  collections::{HashMap, VecDeque},
  sync::LazyLock,
};
use unicode_segmentation::UnicodeSegmentation;

pub struct KeyTable {
  rows: Vec<Vec<Option<char>>>,
  indices: Vec<HashMap<char, usize>>,
}

impl KeyTable {
  pub fn new(count: usize) -> Self {
    Self {
      rows: vec![],
      indices: vec![HashMap::new(); count],
    }
  }
  pub fn len(&self) -> usize {
    self.indices.len()
  }
  pub fn is_empty(&self) -> bool {
    self.indices.is_empty()
  }

  pub fn add_row(&mut self, row: Vec<Option<char>>) {
    assert_eq!(row.len(), self.len());
    for (index, ch) in self.indices.iter_mut().zip(&row) {
      if let Some(ch) = ch {
        index.entry(*ch).or_insert(self.rows.len());
      }
    }
    self.rows.push(row);
  }

  fn convert_char(&self, ch: char, from: usize, to: usize) -> Option<char> {
    self.rows[*self.indices.get(from)?.get(&ch)?]
      .get(to)
      .copied()
      .flatten()
  }

  pub fn convert(&self, text: &str, from: usize, to: usize) -> String {
    let Some(index) = self.indices.get(from) else {
      return text.to_owned();
    };
    if from == to || to >= self.len() {
      return text.to_owned();
    }
    let mut converted = String::with_capacity(text.len());
    converted.extend(text.chars().map(|ch| {
      index
        .get(&ch)
        .and_then(|&row| self.rows[row][to])
        .unwrap_or(ch)
    }));
    converted
  }

  fn detect_char(&self, ch: char, preferred: usize) -> usize {
    let preferred = if preferred < self.len() { preferred } else { 0 };
    if ch.is_whitespace()
      || self
        .indices
        .get(preferred)
        .is_some_and(|index| index.contains_key(&ch))
    {
      return preferred;
    }
    self
      .indices
      .iter()
      .position(|index| index.contains_key(&ch))
      .unwrap_or(preferred)
  }

  pub fn detect(&self, text: &str, preferred: usize) -> usize {
    if self.is_empty() {
      return 0;
    }
    let mut scores = vec![0; self.len()];
    for ch in text.chars().filter(|ch| !ch.is_whitespace()) {
      for (score, index) in scores.iter_mut().zip(&self.indices) {
        *score += usize::from(index.contains_key(&ch));
      }
    }
    let mut best = if preferred < self.len() { preferred } else { 0 };
    for (i, score) in scores.iter().enumerate() {
      if *score > scores[best] {
        best = i;
      }
    }
    best
  }
}

fn is_rtl(c: char) -> bool {
  matches!(c, '\u{0590}'..='\u{05ff}' | '\u{0600}'..='\u{06ff}')
}

static LTR_RUN: LazyLock<Regex> =
  LazyLock::new(|| Regex::new(r"[A-Za-z0-9]+(?:[ .,:/_@'\-][A-Za-z0-9]+)*").unwrap());

pub fn mirror(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  let mut start = 0;
  let mut boundaries = text.match_indices(['\r', '\n']).peekable();
  while let Some((i, sep)) = boundaries.next() {
    out.push_str(&mirror_line(&text[start..i]));
    out.push_str(sep);
    start = i + 1;
    if sep == "\r" && boundaries.peek() == Some(&(start, "\n")) {
      boundaries.next();
      out.push('\n');
      start += 1;
    }
  }
  out.push_str(&mirror_line(&text[start..]));
  out
}

fn mirror_line(line: &str) -> String {
  let mut reversed = String::with_capacity(line.len());
  for cluster in line.graphemes(true).rev() {
    let bracket = match cluster {
      "(" => ")",
      ")" => "(",
      "[" => "]",
      "]" => "[",
      "{" => "}",
      "}" => "{",
      "<" => ">",
      ">" => "<",
      _ => cluster,
    };
    reversed.push_str(bracket);
  }
  if !line.chars().any(is_rtl) {
    return reversed;
  }
  LTR_RUN
    .replace_all(&reversed, |cap: &regex::Captures<'_>| {
      cap[0].chars().rev().collect::<String>()
    })
    .into_owned()
}

pub struct Edit {
  pub backspaces: usize,
  pub text: String,
  pub language: usize,
}

struct Key {
  row: Vec<Option<char>>,
  language: usize,
  shown: char,
}

#[derive(Default)]
pub struct TypedBuffer {
  keys: VecDeque<Key>,
  cycle_start: Option<usize>,
}

impl TypedBuffer {
  pub fn is_empty(&self) -> bool {
    self.keys.is_empty()
  }
  const CAPACITY: usize = 1000;

  pub fn push(&mut self, row: Vec<Option<char>>, language: usize) {
    let Some(Some(shown)) = row.get(language).copied() else {
      return;
    };
    if self.keys.len() == Self::CAPACITY {
      self.keys.pop_front();
    }
    self.keys.push_back(Key {
      row,
      language,
      shown,
    });
    self.cycle_start = None;
  }

  pub fn backspace(&mut self) {
    self.keys.pop_back();
    self.cycle_start = None;
  }

  pub fn clear(&mut self) {
    self.keys.clear();
    self.cycle_start = None;
  }

  pub fn cycle(&mut self) -> Option<Edit> {
    let last = self.keys.back()?;
    if last.row.len() < 2 {
      return None;
    }
    let start = self.cycle_start.unwrap_or_else(|| {
      self
        .keys
        .iter()
        .rposition(|k| k.language != last.language)
        .map_or(0, |i| i + 1)
    });
    let language = (self.keys[start].language + 1) % last.row.len();
    let mut text = String::with_capacity(self.keys.len() - start);
    for key in self.keys.iter_mut().skip(start) {
      if let Some(Some(ch)) = key.row.get(language) {
        key.shown = *ch;
      }
      key.language = language;
      text.push(key.shown);
    }
    self.cycle_start = Some(start);
    Some(Edit {
      backspaces: self.keys.len() - start,
      text,
      language,
    })
  }

  pub fn mirror(&mut self, table: &KeyTable) -> Option<Edit> {
    let language = self.keys.back()?.language;
    let backspaces = self.keys.len();
    let text = mirror(&self.keys.iter().map(|k| k.shown).collect::<String>());
    self.load(&text, table, language);
    Some(Edit {
      backspaces,
      text,
      language,
    })
  }

  pub fn load(&mut self, text: &str, table: &KeyTable, mut language: usize) {
    self.clear();
    // Older characters only affect ambiguous-language ties. Keep the same
    // language state, but avoid making and immediately discarding per-key rows.
    let suffix = text
      .char_indices()
      .rev()
      .nth(Self::CAPACITY - 1)
      .map_or(0, |(i, _)| i);
    for ch in text[..suffix].chars() {
      language = table.detect_char(ch, language);
    }
    self.keys.reserve(text[suffix..].len().min(Self::CAPACITY));
    for ch in text[suffix..].chars() {
      language = table.detect_char(ch, language);
      self.push(
        (0..table.len())
          .map(|to| {
            if to == language {
              Some(ch)
            } else {
              table.convert_char(ch, language, to)
            }
          })
          .collect(),
        language,
      );
    }
  }
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/editor/text.rs"
  ));
}
