//! The interface language reaches the whole app, not only Settings (issue 218).

use nsh_core::geometry::{px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

fn is_chinese(s: &str) -> bool {
  s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// Words of the welcome page and its folder (documents are the user's), and
/// the language's own name in Settings.
const WELCOME_PAGE: &[&str] = &[
  "欢迎使用 Mica",
  "知识库",
  "核心能力",
  "这是一个 100%",
  "无边框融合标题栏",
  "真实多行代码编辑器",
  "中文",
];

/// Every Chinese text shown or spoken, except what the user wrote (`theirs`).
fn chinese(app: &mut Headless, theirs: &[&str]) -> Vec<String> {
  app.settle();
  let screen = app.screen();
  let mut all: Vec<String> = screen.texts().iter().map(|t| t.to_string()).collect();
  let mut spoken = Vec::from_iter(screen.accessibility(None).unwrap());
  while let Some(node) = spoken.pop() {
    all.extend(node.label);
    spoken.extend(node.children);
  }
  all.retain(|t| is_chinese(t) && !theirs.iter().any(|mine| t.contains(mine)));
  all.sort();
  all.dedup();
  all
}

type Left<'a> = Vec<(&'a str, Vec<String>)>;

fn check<'a>(app: &mut Headless, left: &mut Left<'a>, place: &'a str) {
  let found = chinese(app, WELCOME_PAGE);
  if !found.is_empty() {
    left.push((place, found));
  }
}

fn start() -> Headless {
  let mut config = EngineConfig::new(windowed_root::<mica_rust::MicaAppInMemory>());
  config.viewport = size(px(1440.0), px(900.0));
  config.environment.os = nsh_core::platform::Os::Windows;
  let mut app = Headless::start(config).unwrap();
  app.wait_for("欢迎使用 Mica").unwrap();
  app
}

/// What opens a place (in order), its name, and what closes it (else Escape).
type Place<'a> = (&'a [&'a str], &'a str, &'a str);

fn visit<'a>(app: &mut Headless, left: &mut Left<'a>, places: &[Place<'a>]) {
  for (open, place, close) in places {
    for id in *open {
      if let Err(e) = app
        .wait_for(&format!("id:{id}"))
        .and_then(|_| app.press(&format!("id:{id}")))
      {
        left.push((
          place,
          vec![format!(
            "cannot open {id}: {}",
            e.lines().next().unwrap_or("")
          )],
        ));
      }
    }
    check(app, left, place);
    match *close {
      "" => drop(app.press_key("escape")),
      id => drop(app.press(&format!("id:{id}"))),
    }
  }
}

#[test]
fn english_reaches_the_folder_overview() {
  let mut app = start();
  let mut left = Left::new();
  app.press("id:open-settings-btn").unwrap();
  app.press("id:lang-en").unwrap();
  app.press("id:settings-close-btn").unwrap();
  app.hover("id:sidebar-row-0").unwrap();
  let places: &[Place] = &[
    (&["sidebar-row-menu-0"], "sidebar menu", ""),
    (&["ed-breadcrumb-root"], "overview", ""),
    (&["overview-card-menu-0"], "card menu", ""),
    (&["overview-mode-list"], "overview list", ""),
    (&["tab-new-page-btn"], "new tab menu", ""),
  ];
  visit(&mut app, &mut left, places);
  assert!(left.is_empty(), "still Chinese: {left:#?}");
}

#[test]
fn english_reaches_every_part_of_the_app_and_switches_live() {
  let mut app = start();
  // The welcome page is a document: its words are the user's from here on.
  let mut left = Left::new();

  app.press("id:open-settings-btn").unwrap();
  app.wait_for("id:lang-en").unwrap();
  app.press("id:lang-en").unwrap();
  app.wait_for("Appearance").unwrap();
  for tab in [
    "settings-tab-appearance",
    "settings-tab-about",
    "settings-tab-extensions",
    "settings-tab-account",
    "settings-tab-tokens",
    "settings-tab-data",
    "settings-tab-usage-stats",
    "settings-tab-trash",
    "settings-tab-ai",
    "settings-tab-diagnostics",
  ] {
    app.press(&format!("id:{tab}")).unwrap();
    check(&mut app, &mut left, tab);
  }
  app.press("id:settings-close-btn").unwrap();
  check(&mut app, &mut left, "main window");

  let places: &[Place] = &[
    (&["app-menu-btn"], "app menu", ""),
    (&["app-menu-btn", "app-menu-group-view"], "view menu", ""),
    (
      &["app-menu-btn", "app-menu-group-history"],
      "history menu",
      "",
    ),
    (&["app-menu-btn", "app-menu-group-help"], "help menu", ""),
    (&["account-menu-btn"], "account menu", ""),
    (
      &["account-menu-btn", "account-menu-templates-btn"],
      "templates",
      "template-picker-close-btn",
    ),
    (
      &["account-menu-btn", "account-menu-notifications-btn"],
      "notifications",
      "notif-close-btn",
    ),
    (
      &["app-menu-btn", "app-menu-group-help", "app-menu-about"],
      "about",
      "about-close-btn",
    ),
    (&["workspace-switcher-btn"], "workspace switcher", ""),
    (
      &["workspace-switcher-btn", "ws-create-trigger"],
      "new workspace",
      "",
    ),
    (
      &["open-ws-settings-btn"],
      "workspace settings",
      "ws-settings-close",
    ),
    (&["sidebar-sort-btn"], "sort menu", ""),
    (&["ed-more"], "page menu", ""),
    (&["ed-slash-open"], "slash menu", ""),
    (&["open-search-btn"], "search", ""),
    (&["open-graph-btn"], "graph", "graph-dialog-close"),
    (&["toggle-right-panel-btn"], "side panel", ""),
    (
      &["open-version-history-btn"],
      "version history",
      "version-history-close-btn",
    ),
    (&["toggle-split-pane-btn"], "split", "toggle-split-pane-btn"),
    (&["ed-code-block"], "code block", ""),
    (&["ed-table-quick"], "table", ""),
    (&["new-page-btn"], "new page", ""),
    (&["new-folder-btn"], "new folder", ""),
  ];
  visit(&mut app, &mut left, places);
  app.press_key("ctrl+k").unwrap();
  app.wait_for("id:command-palette-modal").unwrap();
  check(&mut app, &mut left, "command palette");
  app.press_key("escape").unwrap();
  assert!(left.is_empty(), "still Chinese: {left:#?}");

  // Back to Chinese without a restart.
  app.press("id:open-settings-btn").unwrap();
  app.press("id:settings-tab-appearance").unwrap();
  app.press("id:lang-zh").unwrap();
  app.wait_for("外观").unwrap();
  app.press("id:settings-close-btn").unwrap();
  app.wait_for("页面").unwrap();
}

/// Rust source with comments and literals blanked, and its string literals.
fn lex(src: &str) -> (Vec<char>, Vec<(usize, String)>) {
  let normalized;
  let src = if src.contains("\r\n") {
    normalized = src.replace("\r\n", "\n");
    normalized.as_str()
  } else {
    src
  };
  let c: Vec<char> = src.chars().collect();
  let (mut code, mut strings, mut i) = (c.clone(), Vec::new(), 0);
  let at = |i: usize| c.get(i).copied().unwrap_or('\0');
  while i < c.len() {
    let start = i;
    if at(i) == '/' && at(i + 1) == '/' {
      while i < c.len() && c[i] != '\n' {
        i += 1;
      }
    } else if at(i) == '/' && at(i + 1) == '*' {
      i += 2;
      while i < c.len() && !(at(i) == '*' && at(i + 1) == '/') {
        i += 1;
      }
      i += 2;
    } else if at(i) == '\'' {
      // A char literal; anything else after a quote is a lifetime.
      let end = if at(i + 1) == '\\' {
        (i + 3..i + 12).find(|&j| at(j) == '\'')
      } else {
        Some(i + 2).filter(|&j| at(j) == '\'')
      };
      i = end.unwrap_or(i) + 1;
    } else if at(i) == 'r'
      && !(i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_'))
      && (at(i + 1) == '"' || at(i + 1) == '#')
      && {
        let hashes = c[i + 1..].iter().take_while(|&&h| h == '#').count();
        at(i + 1 + hashes) == '"'
      }
    {
      let hashes = c[i + 1..].iter().take_while(|&&h| h == '#').count();
      let body = i + 2 + hashes;
      i = body;
      while i < c.len() && !(c[i] == '"' && (1..=hashes).all(|h| at(i + h) == '#')) {
        i += 1;
      }
      strings.push((start, c[body..i.min(c.len())].iter().collect()));
      i += 1 + hashes;
    } else if at(i) == '"' {
      let mut value = String::new();
      i += 1;
      while i < c.len() && c[i] != '"' {
        if c[i] != '\\' {
          value.push(c[i]);
          i += 1;
          continue;
        }
        match at(i + 1) {
          'n' => value.push('\n'),
          't' => value.push('\t'),
          '\n' => {
            i += 2;
            while at(i).is_whitespace() {
              i += 1;
            }
            continue;
          }
          other => value.push(other),
        }
        i += 2;
      }
      strings.push((start, value));
      i += 1;
    } else {
      i += 1;
      continue;
    }
    let end = i.min(c.len());
    code[start..end]
      .iter_mut()
      .filter(|ch| **ch != '\n')
      .for_each(|ch| *ch = ' ');
  }
  (code, strings)
}

/// The items only a test build has, as ranges of `code`.
fn test_items(code: &[char]) -> Vec<std::ops::Range<usize>> {
  let mut out = items_under(code, "#[cfg(test)]");
  out.extend(items_under(code, "#[cfg(all(test,"));
  out
}

fn items_under(code: &[char], marker: &str) -> Vec<std::ops::Range<usize>> {
  let marker: Vec<char> = marker.chars().collect();
  let mut out = Vec::new();
  for start in 0..code.len().saturating_sub(marker.len()) {
    if code[start..start + marker.len()] != marker[..] {
      continue;
    }
    let (mut depth, mut end) = (0, start + marker.len());
    while end < code.len() {
      match code[end] {
        '{' => depth += 1,
        '}' if depth == 1 => break,
        '}' => depth -= 1,
        ';' if depth == 0 => break,
        _ => {}
      }
      end += 1;
    }
    out.push(start..end);
  }
  out
}

/// Chinese that is data rather than interface text.
fn is_data(file: &str, text: &str) -> bool {
  match file {
    // Search words of each emoji, in both languages already.
    "emoji_picker.rs" => true,
    // A new library's first page and its workspace row.
    "app_modals.rs" => text.starts_with("# 欢迎使用 Mica"),
    "store.rs" => text.starts_with("INSERT "),
    // Property values written to a page stay canonical in every language.
    "database_view.rs" => text.starts_with("---\nstatus: "),
    // The name of the language in its own language.
    "tab_appearance.rs" => matches!(text, "中文" | "语言：简体中文"),
    // The Chinese half of `tr(concat!(…), concat!(…))`.
    "templates.rs" => true,
    // A line that only a test build prints.
    "extension_renderers.rs" => text.starts_with("测试"),
    _ => false,
  }
}

#[test]
fn every_chinese_string_in_the_source_has_english() {
  assert_eq!(lex("\"甲\\\r\n  乙\r\n丙\"").1[0].1, "甲乙\n丙");
  assert_eq!(lex("r#\"甲\r\n乙\"#").1[0].1, "甲\n乙");
  let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
  let mut dirs: Vec<_> = [
    "src",
    "../../crates/mica-client/src",
    "../../crates/mica-board/src/session",
    "../../crates/mica-core/src",
    "../../crates/mica-editor/src",
  ]
  .iter()
  .map(|d| root.join(d))
  .collect();
  let (mut seen, mut missing) = (0, Vec::new());
  while let Some(dir) = dirs.pop() {
    for entry in std::fs::read_dir(&dir).unwrap() {
      let path = entry.unwrap().path();
      let name = path.file_name().unwrap().to_string_lossy().into_owned();
      if path.is_dir() {
        if name != "tests" {
          dirs.push(path);
        }
        continue;
      }
      if !name.ends_with(".rs") || name.ends_with("tests.rs") || name == "i18n.rs" {
        continue;
      }
      let (code, strings) = lex(&std::fs::read_to_string(&path).unwrap());
      let tests = test_items(&code);
      for (at, text) in strings {
        if !is_chinese(&text) || tests.iter().any(|t| t.contains(&at)) {
          continue;
        }
        seen += 1;
        let before: String = code[at.saturating_sub(80)..at].iter().collect();
        let both_languages = ["tf!(", "tr("]
          .iter()
          .any(|m| before.trim_end().ends_with(m));
        if !both_languages && !is_data(&name, &text) && mica_client::i18n::english(&text).is_none()
        {
          let line = code[..at].iter().filter(|c| **c == '\n').count() + 1;
          missing.push(format!("{}:{line} {text:?}", path.display()));
        }
      }
    }
  }
  assert!(seen > 1000, "the scan found only {seen} strings");
  assert!(
    missing.is_empty(),
    "add these to crates/mica-client/src/i18n/en.tsv, or write them with tf!:\n{}",
    missing.join("\n")
  );
}
