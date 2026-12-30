//! `[[Page]]` links of other note apps, turned into ordinary links on import. In Mica's
//! own Markdown `[[Page]]` is plain text, as in any standard Markdown.

use mica_md::Block;
use mica_md::page_link::encode_segment;
use serde_json::{Value, json};

/// Convert the `[[…]]` in a block and its table cells for which `resolve` finds a page.
/// `resolve` gets a file link (`Folder/Page.md#Heading`) and returns the link to store.
pub(crate) fn convert(block: &mut Block, resolve: &impl Fn(&str) -> Option<String>) {
  if let Some(text) = convert_text(&block.text, &mut block.data, resolve) {
    block.text = text;
  }
  let rows = block.data.get_mut("rows").and_then(Value::as_array_mut);
  for cell in rows
    .into_iter()
    .flatten()
    .filter_map(Value::as_array_mut)
    .flatten()
  {
    let Some(text) = cell.as_str().or_else(|| cell.get("text")?.as_str()) else {
      continue;
    };
    let text = text.to_string();
    let mut data = match cell {
      Value::Object(_) => cell.take(),
      _ => json!({}),
    };
    match convert_text(&text, &mut data, resolve) {
      Some(text) => {
        data["text"] = json!(text);
        *cell = data;
      }
      None if data.get("text").is_some() => *cell = data,
      None => *cell = json!(text),
    }
  }
}

/// The text with its `[[…]]` replaced by their labels; the links are added to the marks
/// in `data`. None when nothing changed.
fn convert_text(
  text: &str,
  data: &mut Value,
  resolve: &impl Fn(&str) -> Option<String>,
) -> Option<String> {
  if !text.contains("[[") {
    return None;
  }
  let empty = Vec::new();
  let old_marks = data
    .get("marks")
    .and_then(Value::as_array)
    .unwrap_or(&empty);
  let span = |mark: &Value| {
    let at = |key| mark.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
    (at("start"), at("end"))
  };
  // Code and formulas say `[[` literally; a link cannot hold another.
  let literal = |from: usize, to: usize| {
    old_marks.iter().any(|mark| {
      let kind = mark.get("type").and_then(Value::as_str);
      let (start, end) = span(mark);
      matches!(kind, Some("code" | "math" | "link")) && start < to && from < end
    })
  };

  let mut out = String::with_capacity(text.len());
  let mut out_len = 0;
  let mut links = Vec::new();
  // Where each replaced piece was and is, in UTF-16 units: (start, end, new start, new end).
  let mut moved: Vec<(usize, usize, usize, usize)> = Vec::new();
  let mut rest = text;
  let mut at = 0;
  while let Some(open) = rest.find("[[") {
    let Some(len) = rest[open + 2..].find("]]") else {
      break;
    };
    // `[[a [[b]]`: the link is the inner one.
    let open = open + rest[open..open + 2 + len].rfind("[[").unwrap_or(0);
    let close = open + rest[open..].find("]]")? + 2;
    let embed = open > 0 && rest.as_bytes()[open - 1] == b'!';
    let start = open - usize::from(embed);
    let (before, whole) = (&rest[..start], &rest[start..close]);
    let from = at + utf16(before);
    let to = from + utf16(whole);
    let link = parse(&rest[open + 2..close - 2])
      .filter(|_| !literal(from, to))
      .and_then(|(target, label)| Some((resolve(&target)?, label)));
    out.push_str(before);
    out_len += utf16(before);
    if let Some((href, label)) = link {
      let end = out_len + utf16(&label);
      links.push(json!({ "type": "link", "href": href, "start": out_len, "end": end }));
      moved.push((from, to, out_len, end));
      out.push_str(&label);
      out_len = end;
    } else {
      out.push_str(whole);
      out_len += utf16(whole);
    }
    rest = &rest[close..];
    at = to;
  }
  if links.is_empty() {
    return None;
  }
  out.push_str(rest);

  let shift = |pos: usize, is_end: bool| {
    let Some(&(start, end, new_start, new_end)) = moved.iter().rfind(|m| m.0 < pos) else {
      return pos;
    };
    if pos >= end {
      pos - end + new_end
    } else if is_end || pos == start {
      new_end
    } else {
      new_start
    }
  };
  let mut marks: Vec<Value> = old_marks
    .iter()
    .map(|mark| {
      let (start, end) = span(mark);
      let mut mark = mark.clone();
      mark["start"] = json!(shift(start, false));
      mark["end"] = json!(shift(end, true));
      mark
    })
    .collect();
  marks.extend(links);
  if !data.is_object() {
    *data = json!({});
  }
  data["marks"] = Value::Array(marks);
  Some(out)
}

fn utf16(text: &str) -> usize {
  text.encode_utf16().count()
}

/// The file and the label a `[[…]]` names. None when it names no page: a heading of the
/// same page, or another kind of file.
fn parse(inner: &str) -> Option<(String, String)> {
  let (target, alias) = match inner.split_once('|') {
    Some((target, alias)) => (target, Some(alias.trim())),
    None => (inner, None),
  };
  let target = target.trim();
  let (page, heading) = match target.split_once('#') {
    Some((page, heading)) => (page.trim(), Some(heading.trim())),
    None => (target, None),
  };
  if page.is_empty() || page.contains('\n') {
    return None;
  }
  let name = page
    .strip_suffix(".md")
    .filter(|name| !name.is_empty())
    .unwrap_or(page);
  let path: Vec<String> = name.split('/').map(encode_segment).collect();
  let mut file = path.join("/") + ".md";
  if let Some(heading) = heading.filter(|heading| !heading.is_empty()) {
    file.push('#');
    file.push_str(&encode_segment(heading));
  }
  let label = alias.filter(|alias| !alias.is_empty());
  let label = label.map_or_else(|| target.replace('#', " > "), str::to_string);
  Some((file, label))
}

#[cfg(test)]
mod tests {
  use crate::{ImportLinks, ImportMode, ZipFileEntry, plan_import};
  use mica_md::compat::{export_markdown, import_markdown};

  fn import(files: &[(&str, &str)], from: &str) -> String {
    let entries = files
      .iter()
      .map(|(name, text)| ZipFileEntry {
        name: name.to_string(),
        bytes: text.as_bytes().to_vec(),
      })
      .collect();
    let plan = plan_import(entries, false, ImportMode::AsIs).unwrap();
    let links = ImportLinks::new(&plan, &|i| plan.pages[i].title.to_lowercase());
    let page = &plan.pages[plan.page_by_path[from]];
    let mut payload = import_markdown(&page.markdown, "r");
    links.connect(from, &mut payload);
    export_markdown(&payload).unwrap()
  }

  #[test]
  fn wiki_links_become_ordinary_links() {
    let others = [
      ("a/Setup.md", "x"),
      ("b/主流 CMDB.md", "x"),
      ("b/Twin.md", "x"),
      ("a/Twin.md", "x"),
    ];
    for (text, want) in [
      ("[[Setup]]", "[Setup](/page/setup)"),
      ("[[setup]]", "[setup](/page/setup)"),
      ("[[a/Setup|装]]", "[装](/page/setup)"),
      (
        "[[Setup.md#安装 步骤]]",
        "[Setup.md > 安装 步骤](/page/setup#安装%20步骤)",
      ),
      ("![[Setup]]", "[Setup](/page/setup)"),
      (
        "前 **[[主流 CMDB]]** 后 *[[Setup|s]] x* 尾",
        "前 [**主流 CMDB**](</page/主流 cmdb>) 后 *[s](/page/setup) x* 尾",
      ),
      (
        "| A |\n|---|\n| 看 [[Setup\\|装]] |",
        "| A |\n| --- |\n| 看 [装](/page/setup) |",
      ),
      ("[x](a/Setup.md#top)", "[x](/page/setup#top)"),
    ] {
      let mut files = others.to_vec();
      files.push(("Home.md", text));
      assert_eq!(import(&files, "Home.md"), want, "{text}");
    }
    // Not a page, more than one, or not a link at all: stays as it is.
    for text in [
      "[[Missing]]",
      "[[Twin]]",
      "[[#Here]]",
      "`[[Setup]]`",
      "```\n[[Setup]]\n```",
      "$[[Setup]]$",
    ] {
      let mut files = others.to_vec();
      files.push(("Home.md", text));
      let same = export_markdown(&import_markdown(text, "r")).unwrap();
      assert_eq!(import(&files, "Home.md"), same, "{text}");
    }
  }

  #[test]
  fn our_own_archive_says_what_the_page_says() {
    let manifest = r#"{"generator":"mica","version":1,"pages":[]}"#;
    let files = [
      ("manifest.json", manifest),
      ("Setup.md", "x"),
      ("Home.md", "[[Setup]] [x](Setup.md)"),
    ];
    assert_eq!(
      import(&files, "Home.md"),
      "\\[\\[Setup\\]\\] [x](/page/setup)"
    );
  }
}
