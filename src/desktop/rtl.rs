//! Windows shapes bidirectional runs, but GPUI 0.13 wraps a shaped visual line.
//! For RTL paragraphs, wrap logical words first and shape each display line separately.
use gpui_kit::*;
use regex::Regex;
use std::sync::LazyLock;

static LATIN_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
  Regex::new(r"[A-Za-z0-9]+(?:[+./:@_-][A-Za-z0-9]+)*(?: +[A-Za-z0-9]+(?:[+./:@_-][A-Za-z0-9]+)*)*")
    .expect("static LTR token pattern")
});

fn embed_rtl(text: &str) -> SharedString {
  let mut line = String::with_capacity(text.len() + 12);
  line.push('\u{202b}'); // Right-to-left embedding: punctuation follows its own RTL line.
  // Windows can return layout names in English even with a Hebrew UI.
  if text.is_ascii() {
    line.push('\u{2066}');
    line.push_str(text);
    line.push('\u{2069}');
    line.push('\u{202c}');
    return line.into();
  }
  let mut end = 0;
  for token in LATIN_TOKEN.find_iter(text) {
    line.push_str(&text[end..token.start()]);
    line.push('\u{2066}'); // Left-to-right isolate.
    line.push_str(token.as_str());
    line.push('\u{2069}');
    end = token.end();
  }
  line.push_str(&text[end..]);
  line.push('\u{202c}');
  line.into()
}

pub(in crate::desktop) fn directed(rtl: bool, text: &str) -> SharedString {
  if rtl {
    embed_rtl(text)
  } else {
    SharedString::from(text.to_string())
  }
}

pub(super) fn paragraph(rtl: bool, text: &str) -> AnyElement {
  let logical = SharedString::from(text.to_string());
  if !rtl {
    return logical.into_any_element();
  }
  div()
    .id(logical.clone())
    .role(Role::Label)
    .aria_label(logical.clone())
    .child(RtlParagraph(logical))
    .into_any_element()
}

fn wrap_logically<T>(
  text: &str,
  width: Option<Pixels>,
  mut shape: impl FnMut(&str) -> (T, Pixels),
) -> Vec<T> {
  let mut result = Vec::new();
  for paragraph in text.split('\n') {
    let Some(max_width) = width else {
      result.push(shape(paragraph).0);
      continue;
    };
    let mut line = String::new();
    let mut previous = None;
    for word in paragraph.split_whitespace() {
      let before = line.len();
      if before != 0 {
        line.push(' ');
      }
      line.push_str(word);
      let (current, current_width) = shape(&line);
      if current_width > max_width && before != 0 {
        if let Some(last) = previous.take() {
          result.push(last);
        }
        line.clear();
        line.push_str(word);
        previous = Some(shape(&line).0);
      } else {
        previous = Some(current);
      }
    }
    result.push(previous.unwrap_or_else(|| shape("").0));
  }
  result
}

fn shape_logical_lines(
  text: &str,
  width: Option<Pixels>,
  style: &TextStyle,
  font_size: Pixels,
  window: &Window,
) -> Vec<ShapedLine> {
  let ts = window.text_system();
  wrap_logically(text, width, |line| {
    let line = embed_rtl(line);
    let run = style.to_run(line.len());
    let shaped = ts.shape_line(line, font_size, &[run], None);
    let width = shaped.width;
    (shaped, width)
  })
}

struct RtlParagraph(SharedString);

impl Element for RtlParagraph {
  type RequestLayoutState = (TextStyle, Pixels, Pixels);
  type PrepaintState = Vec<ShapedLine>;

  fn id(&self) -> Option<ElementId> {
    None
  }

  fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
    None
  }

  fn request_layout(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    window: &mut Window,
    _: &mut App,
  ) -> (LayoutId, Self::RequestLayoutState) {
    let style = window.text_style();
    let em = window.rem_size();
    let font_size = style.font_size.to_pixels(em);
    let line_height = window.pixel_snap(style.line_height.to_pixels(font_size.into(), em));
    let measured_style = style.clone();
    let text = self.0.clone();
    let layout =
      window.request_measured_layout(Style::default(), move |known, available, window, _| {
        let width = known.width.or(match available.width {
          AvailableSpace::Definite(w) => Some(w),
          AvailableSpace::MinContent => Some(px(0.)),
          AvailableSpace::MaxContent => None,
        });
        let lines = shape_logical_lines(&text, width, &measured_style, font_size, window);
        let measured_width = lines
          .iter()
          .map(|line| line.width)
          .fold(px(0.), Pixels::max);
        size(
          known.width.unwrap_or(measured_width),
          known.height.unwrap_or(line_height * lines.len() as f32),
        )
      });
    (layout, (style, font_size, line_height))
  }

  fn prepaint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    state: &mut Self::RequestLayoutState,
    window: &mut Window,
    _: &mut App,
  ) -> Self::PrepaintState {
    shape_logical_lines(&self.0, Some(bounds.size.width), &state.0, state.1, window)
  }

  fn paint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    state: &mut Self::RequestLayoutState,
    lines: &mut Self::PrepaintState,
    window: &mut Window,
    cx: &mut App,
  ) {
    let line_height = state.2;
    for (i, line) in lines.iter().enumerate() {
      let origin = bounds.origin + point(px(0.), line_height * i as f32);
      let _ = line.paint(
        origin,
        line_height,
        TextAlign::Right,
        Some(bounds.size.width),
        window,
        cx,
      );
    }
  }
}

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/desktop/rtl.rs"
  ));
}
