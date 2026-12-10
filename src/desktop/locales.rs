use std::{collections::HashMap, sync::LazyLock};

type Lexicon = HashMap<&'static str, &'static str>;

fn parse(source: &'static str) -> Lexicon {
  source
    .lines()
    .filter_map(|line| line.split_once('='))
    .collect()
}

static EN: LazyLock<Lexicon> = LazyLock::new(|| parse(include_str!("../../locales/en.ini")));
static HE: LazyLock<Lexicon> = LazyLock::new(|| parse(include_str!("../../locales/he.ini")));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
  En,
  He,
}

impl Locale {
  pub const ALL: [Self; 2] = [Self::En, Self::He];

  pub fn code(self) -> &'static str {
    self.entries()["meta.code"]
  }

  pub fn from_code(code: &str) -> Option<Self> {
    Self::ALL.into_iter().find(|locale| locale.code() == code)
  }

  pub fn name(self) -> &'static str {
    self.entries()["meta.name"]
  }

  pub fn glyph(self) -> char {
    self.entries()["meta.glyph"].chars().next().unwrap_or('A')
  }

  pub fn rtl(self) -> bool {
    self.entries()["meta.direction"] == "rtl"
  }

  fn entries(self) -> &'static Lexicon {
    match self {
      Self::En => &EN,
      Self::He => &HE,
    }
  }
}

pub fn tr(he: bool, key: &'static str) -> &'static str {
  (if he { HE.get(key) } else { None })
    .or_else(|| EN.get(key))
    .copied()
    .unwrap_or(key)
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/desktop/locales.rs"
  ));
}
