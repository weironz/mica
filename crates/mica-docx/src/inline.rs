use super::*;

// Edit data already stores plain text and UTF-16 mark ranges. Parsing Markdown
// again would change literal punctuation and shift every mark after an emoji.
pub(super) fn block_text(b: &Block) -> InlineText {
  InlineText {
    text: b.text.clone(),
    marks: b
      .data
      .get("marks")
      .and_then(Value::as_array)
      .into_iter()
      .flatten()
      .filter_map(|v| serde_json::from_value(v.clone()).ok())
      .collect(),
  }
}

enum Part<'a> {
  Text(&'a str),
  Graphic(GraphicKey),
}

fn walk<E>(
  value: &InlineText,
  mut visit: impl FnMut(Part<'_>, &[&mica_md::Mark]) -> Result<(), E>,
) -> Result<(), E> {
  use std::collections::BTreeMap;
  // A single UTF-16 to byte lookup per mark; never slice a surrogate pair in two.
  let mut utf16 = 0;
  let mut offsets = Vec::with_capacity(value.text.len() + 1);
  for (byte, c) in value.text.char_indices() {
    offsets.push((utf16, byte));
    utf16 += c.len_utf16();
  }
  offsets.push((utf16, value.text.len()));
  let byte_at = |i: usize| {
    offsets
      .binary_search_by_key(&i, |x| x.0)
      .ok()
      .map(|j| offsets[j].1)
  };
  let mut starts = BTreeMap::<usize, Vec<&mica_md::Mark>>::new();
  let mut cuts = vec![0, value.text.len()];
  for m in &value.marks {
    if let (Some(start), Some(end)) = (byte_at(m.start), byte_at(m.end))
      && start <= end
    {
      starts.entry(start).or_default().push(m);
      cuts.extend([start, end]);
    }
  }
  cuts.sort_unstable();
  cuts.dedup();
  let mut active: Vec<&mica_md::Mark> = Vec::new();
  let mut skip_until = 0;
  for (i, &start) in cuts.iter().enumerate() {
    active.retain(|m| byte_at(m.end).is_some_and(|end| end > start));
    if let Some(new) = starts.get(&start) {
      active.extend(new);
    }
    if start < skip_until {
      continue;
    }
    if let Some(new) = starts.get(&start) {
      for &m in new {
        let kind = match m.kind.as_str() {
          "image" => GraphicKind::Image,
          "math" => GraphicKind::InlineMath,
          _ => continue,
        };
        let end = byte_at(m.end).expect("validated mark");
        let source = match kind {
          GraphicKind::Image => m.href.as_deref().unwrap_or(""),
          _ => value.text[start..end].trim(),
        };
        visit(
          Part::Graphic(GraphicKey {
            kind,
            source: source.to_owned(),
          }),
          &active,
        )?;
        skip_until = end;
        if end > start {
          break;
        }
      }
    }
    if start >= skip_until
      && let Some(&end) = cuts.get(i + 1)
      && start < end
    {
      let mut segment = &value.text[start..end];
      // A formatting boundary can fall between the escape and its line feed.
      if value.text[end..].starts_with('\n') {
        segment = segment.strip_suffix('\\').unwrap_or(segment);
      }
      visit(Part::Text(segment), &active)?;
    }
  }
  Ok(())
}

pub(super) fn for_graphics(value: &InlineText, mut add: impl FnMut(GraphicKey)) {
  let Ok(()) = walk(value, |part, _| -> Result<(), std::convert::Infallible> {
    if let Part::Graphic(key) = part {
      add(key);
    }
    Ok(())
  });
}

pub(super) fn text_run(mut run: Run, text: &str) -> Run {
  let mut from = 0;
  for (i, c) in text
    .char_indices()
    .filter(|(_, c)| matches!(c, '\n' | '\t' | '\r') || c.is_control())
  {
    if i > from {
      run = run.add_text(&text[from..i]);
    }
    match c {
      '\n' => run = run.add_break(BreakType::TextWrapping),
      '\t' => run = run.add_tab(),
      _ => {}
    }
    from = i + c.len_utf8();
  }
  if from < text.len() {
    run = run.add_text(&text[from..]);
  }
  run
}

pub(super) fn paragraph(
  p: Paragraph,
  value: &InlineText,
  graphics: &Graphics,
  width: f64,
  header: bool,
) -> Result<Paragraph, ExportError> {
  let mut p = Some(p);
  walk(value, |part, active| {
    let mut run = match part {
      Part::Graphic(key) => graphic_run(&key, graphics, width)?,
      Part::Text(s) => text_run(Run::new(), &s.replace("\\\n", "\n")),
    };
    if header {
      run = run.bold();
    }
    let mut href = None;
    for mark in active {
      run = match mark.kind.as_str() {
        "bold" => run.bold(),
        "italic" => run.italic(),
        "strike" => run.strike(),
        "highlight" => run.highlight("yellow"),
        "underline" => run.underline("single"),
        "code" => run.fonts(RunFonts::new().ascii("Consolas").hi_ansi("Consolas")),
        "link" => {
          href = mark.href.as_deref();
          run.color("0563C1").underline("single")
        }
        _ => run,
      }
    }
    let prior = p.take().expect("current paragraph");
    p = Some(match href {
      Some(target) if !target.is_empty() => {
        let (target, kind) = target
          .strip_prefix('#')
          .map(|s| (s, HyperlinkType::Anchor))
          .unwrap_or((target, HyperlinkType::External));
        prior.add_hyperlink(Hyperlink::new(target, kind).add_run(run))
      }
      _ => prior.add_run(run),
    });
    Ok(())
  })?;
  Ok(p.expect("finished paragraph"))
}

pub(super) fn formula_positions(xml: String) -> String {
  const MARKER: &str = r#"<w:rStyle w:val="MicaInlineMathDrop"#;
  let Some(first) = xml.find(MARKER) else {
    return xml;
  };
  let mut out = String::with_capacity(xml.len());
  out.push_str(&xml[..first]);
  let mut rest = &xml[first..];
  while let Some(i) = rest.find(MARKER) {
    out.push_str(&rest[..i]);
    rest = &rest[i + MARKER.len()..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
      && let Some(tail) = rest[digits..]
        .strip_prefix("\" />")
        .or_else(|| rest[digits..].strip_prefix("\"/>"))
    {
      out.push_str("<w:position w:val=\"-");
      out.push_str(&rest[..digits]);
      out.push_str("\"/>");
      rest = tail;
    } else {
      out.push_str(MARKER);
    }
  }
  out.push_str(rest);
  out
}
