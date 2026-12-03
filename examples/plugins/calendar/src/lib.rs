//! A self-contained author example using the public extension v1 JSON ABI.
use chrono::{Datelike, Months, NaiveDate};
use mica_plugin_sdk::serde_json::{self, json};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

#[derive(Deserialize)]
struct Request<'a> {
  api_version: u32,
  kind: &'a str,
  contribution: &'a str,
  #[serde(default, borrow)]
  settings: Settings<'a>,
  #[serde(borrow)]
  input: Input<'a>,
}

#[derive(Default, Deserialize)]
struct Settings<'a> {
  #[serde(rename = "recent-limit")]
  recent_limit: Option<&'a str>,
}

#[derive(Deserialize)]
struct Input<'a> {
  today: &'a str,
  action: Option<&'a str>,
  value: Option<&'a str>,
  #[serde(default)]
  navigation: Saved,
  #[serde(default, borrow)]
  pages: Vec<Note<'a>>,
  coverage: Option<&'a str>,
  #[serde(default)]
  has_more: bool,
}

#[derive(Default, Deserialize)]
struct Saved {
  year: Option<i32>,
  month: Option<u32>,
  #[serde(default)]
  created: i32,
}

#[derive(Serialize)]
struct Navigation {
  year: i32,
  month: u32,
  created: i32,
}

#[derive(Deserialize)]
struct Note<'a> {
  id: &'a str,
  #[serde(borrow)]
  title: Cow<'a, str>,
  created_local: Option<&'a str>,
  updated_local: Option<&'a str>,
}

#[derive(Serialize)]
struct OptionLabel {
  label: &'static str,
  value: &'static str,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Node<'a> {
  Text {
    text: Cow<'a, str>,
  },
  Button {
    label: &'a str,
    action: Cow<'a, str>,
  },
  Select {
    label: &'static str,
    action: &'static str,
    selected: &'static str,
    options: [OptionLabel; 2],
  },
  Empty {
    message: &'static str,
  },
  Row {
    children: Vec<Self>,
  },
  Column {
    children: Vec<Self>,
  },
  Grid {
    columns: u8,
    children: Vec<Self>,
  },
  List {
    children: Vec<Self>,
  },
}

fn text<'a>(value: impl Into<Cow<'a, str>>) -> Node<'a> {
  Node::Text { text: value.into() }
}

fn button<'a>(label: &'a str, action: impl Into<Cow<'a, str>>) -> Node<'a> {
  Node::Button {
    label,
    action: action.into(),
  }
}

fn page_button<'a>(note: &'a Note<'_>) -> Node<'a> {
  let label = if note.title.trim().is_empty() {
    "未命名页面"
  } else {
    &note.title
  };
  button(label, format!("open:{}", note.id))
}

fn calendar<'a>(
  pages: &'a [Note<'_>],
  first: NaiveDate,
  next: NaiveDate,
  created: bool,
) -> Vec<Node<'a>> {
  let mut grid: Vec<_> = ["一", "二", "三", "四", "五", "六", "日"]
    .into_iter()
    .map(text)
    .collect();
  grid.extend((0..first.weekday().num_days_from_monday()).map(|_| text("")));
  let days = (next - first).num_days() as usize;
  let mut dates: Vec<Vec<Node>> = (0..days).map(|_| Vec::new()).collect();
  for note in pages {
    let date = if created {
      note.created_local
    } else {
      note.updated_local
    };
    if let Some(day) = date.and_then(|s| s.parse::<NaiveDate>().ok())
      && (first..next).contains(&day)
    {
      dates[(day - first).num_days() as usize].push(page_button(note));
    }
  }
  for (index, mut notes) in dates.into_iter().enumerate() {
    let number = text((index + 1).to_string());
    if notes.is_empty() {
      grid.push(number);
    } else {
      notes.insert(0, number);
      grid.push(Node::Column { children: notes });
    }
  }
  vec![
    text(format!("{} 年 {} 月", first.year(), first.month())),
    Node::Row {
      children: vec![
        button("上个月", "previous"),
        button("下个月", "following"),
        Node::Select {
          label: "日期字段",
          action: "date-field",
          selected: if created { "created" } else { "modified" },
          options: [
            OptionLabel {
              label: "修改日期",
              value: "modified",
            },
            OptionLabel {
              label: "创建日期",
              value: "created",
            },
          ],
        },
      ],
    },
    Node::Grid {
      columns: 7,
      children: grid,
    },
  ]
}

#[derive(Serialize)]
struct Presentation<'a> {
  #[serde(rename = "type")]
  kind: &'static str,
  navigation: Navigation,
  root: Node<'a>,
}

fn response(bytes: &[u8]) -> Option<Vec<u8>> {
  let req: Request = serde_json::from_slice(bytes).ok()?;
  if req.api_version != 1 || req.kind != "view" {
    return None;
  }
  let input = &req.input;
  let action = input.action.unwrap_or("");
  if let Some(id) = action.strip_prefix("open:") {
    return serde_json::to_vec(&json!({"type":"open_page","page_id":id})).ok();
  }
  let today = input.today.parse::<NaiveDate>().ok()?;
  let nav = &input.navigation;
  let mut first = NaiveDate::from_ymd_opt(
    nav.year.unwrap_or(today.year()),
    nav.month.unwrap_or(today.month()),
    1,
  )?;
  let mut created = nav.created == 1;
  let query = input.coverage.is_none();
  if query {
    match action {
      "previous" => first = first.checked_sub_months(Months::new(1))?,
      "following" => first = first.checked_add_months(Months::new(1))?,
      "date-field" => created = input.value == Some("created"),
      _ => {}
    }
  }
  let navigation = Navigation {
    year: first.year(),
    month: first.month(),
    created: i32::from(created),
  };
  let recent = req.contribution == "recent";
  let next = first.checked_add_months(Months::new(1))?;
  if query {
    let key = if created { "created" } else { "modified" };
    let limit = if recent {
      match req.settings.recent_limit {
        Some("5") => 5,
        Some("15") => 15,
        _ => 10,
      }
    } else {
      20
    };
    let mut reply = json!({"type":"query_pages","filter":{"sort":key,"date_field":key,"descending":recent},"limit":limit,"next":action=="next-page","navigation":navigation});
    if !recent {
      reply["from_local"] = json!(first.to_string());
      reply["until_local"] = json!(next.to_string());
    }
    return serde_json::to_vec(&reply).ok();
  }
  let mut children = if recent {
    vec![
      text("近期笔记"),
      if input.pages.is_empty() {
        Node::Empty {
          message: "当前目录没有笔记",
        }
      } else {
        Node::List {
          children: input.pages.iter().map(page_button).collect(),
        }
      },
    ]
  } else {
    calendar(&input.pages, first, next, created)
  };
  if input.has_more {
    children.push(button("下一页", "next-page"));
  }
  serde_json::to_vec(&Presentation {
    kind: "present",
    navigation,
    root: Node::Column { children },
  })
  .ok()
}

fn render(bytes: &[u8]) -> Vec<u8> {
  response(bytes)
    .unwrap_or_else(|| br#"{"type":"empty","message":"Invalid calendar request"}"#.to_vec())
}

mica_plugin_sdk::export_guest!(json_bytes = render);
