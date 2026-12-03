//! A self-contained author example. Only the public extension v1 JSON ABI crosses the boundary.
use chrono::{Datelike, Months, NaiveDate};
use mica_plugin_sdk::serde_json::{Value, json};

fn text(s: impl Into<String>) -> Value {
  json!({"type":"text","text":s.into()})
}
fn button(label: &str, action: &str) -> Value {
  json!({"type":"button","label":label,"action":action})
}
fn group(kind: &str, children: Vec<Value>) -> Value {
  // Move the already-built children into their parent once.
  let mut node = json!({"type":kind});
  node["children"] = Value::Array(children);
  node
}
fn page_button(page: &Value) -> Value {
  button(
    page["title"].as_str().unwrap_or("未命名页面"),
    &format!("open:{}", page["id"].as_str().unwrap_or_default()),
  )
}

fn render(request: &Value) -> Option<Value> {
  let input = &request["input"];
  let action = input["action"].as_str().unwrap_or("");
  if let Some(id) = action.strip_prefix("open:") {
    return Some(json!({"type":"open_page","page_id":id}));
  }
  let today = input["today"].as_str()?.parse::<NaiveDate>().ok()?;
  let nav = &input["navigation"];
  let year = nav["year"].as_i64().unwrap_or(today.year().into()) as i32;
  let month = nav["month"].as_u64().unwrap_or(today.month().into()) as u32;
  let mut first = NaiveDate::from_ymd_opt(year, month, 1)?;
  let mut created = nav["created"].as_i64() == Some(1);
  let show = input["coverage"].is_string();
  if !show {
    match action {
      "previous" => first = first.checked_sub_months(Months::new(1))?,
      "following" => first = first.checked_add_months(Months::new(1))?,
      "date-field" => created = input["value"] == "created",
      _ => {}
    }
  }
  let navigation = json!({"year":first.year(),"month":first.month(),"created":i32::from(created)});
  let recent = request["contribution"] == "recent";
  let key = if created { "created" } else { "modified" };
  let next_month = first.checked_add_months(Months::new(1))?;
  if !show {
    let mut query = json!({"type":"query_pages","filter":{"sort":key,"date_field":key,"descending":recent},"limit":if recent {10}else{20},"next":action=="next-page","navigation":navigation});
    if !recent {
      query["from_local"] = json!(first.to_string());
      query["until_local"] = json!(next_month.to_string());
    }
    return Some(query);
  }
  let pages = input["pages"]
    .as_array()
    .map(Vec::as_slice)
    .unwrap_or_default();
  let mut body = Vec::new();
  if recent {
    body.push(text("近期笔记"));
    if pages.is_empty() {
      body.push(json!({"type":"empty","message":"当前目录没有笔记"}));
    } else {
      body.push(group("list", pages.iter().map(page_button).collect()));
    }
  } else {
    body.push(text(format!("{} 年 {} 月", first.year(), first.month())));
    body.push(
      json!({"type":"row","children":[button("上个月","previous"),button("下个月","following"),
      {"type":"select","label":"日期字段","action":"date-field","selected":key,"options":[
      {"label":"修改日期","value":"modified"},{"label":"创建日期","value":"created"}]}]}),
    );
    let mut grid: Vec<Value> = ["一", "二", "三", "四", "五", "六", "日"]
      .into_iter()
      .map(text)
      .collect();
    grid.extend((0..first.weekday().num_days_from_monday()).map(|_| text("")));
    let local_field = if created {
      "created_local"
    } else {
      "updated_local"
    };
    let days = (next_month - first).num_days() as usize;
    let mut notes = vec![Vec::new(); days];
    for page in pages {
      if let Some(day) = page[local_field]
        .as_str()
        .and_then(|s| s.parse::<NaiveDate>().ok())
        && (first..next_month).contains(&day)
      {
        notes[(day - first).num_days() as usize].push(page_button(page));
      }
    }
    for (index, mut notes) in notes.into_iter().enumerate() {
      let number = text((index + 1).to_string());
      if notes.is_empty() {
        grid.push(number);
      } else {
        notes.insert(0, number);
        grid.push(group("column", notes));
      }
    }
    let mut calendar = group("grid", grid);
    calendar["columns"] = json!(7);
    body.push(calendar);
  }
  if input["has_more"] == true {
    body.push(button("下一页", "next-page"));
  }
  let mut presentation = json!({"type":"present"});
  presentation["navigation"] = navigation;
  presentation["root"] = group("column", body);
  Some(presentation)
}

mica_plugin_sdk::export_guest!(render);
