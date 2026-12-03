use mica_plugin_sdk::serde_json::{Value, json};

fn handle(request: &Value) -> Option<Value> {
  if request["kind"] != "render" || request["input"]["fence"] != "mica-example-timeline-events" {
    return None;
  }
  let source = request["input"]["source"].as_str()?;
  let mut items = Vec::new();
  for (index, line) in source.lines().enumerate() {
    let line = line.trim();
    if line.is_empty() {
      continue;
    }
    let Some((date, event)) = line.split_once('|').map(|(d, e)| (d.trim(), e.trim())) else {
      return Some(json!({"type":"error","message":format!("第 {} 行需要日期 | 事件", index+1)}));
    };
    if date.is_empty() || event.is_empty() {
      return Some(json!({"type":"error","message":format!("第 {} 行缺少日期或事件",index+1)}));
    }
    items.push(json!({"type":"text","text":format!("{date} · {event}")}));
  }
  let root = if items.is_empty() {
    json!({"type":"empty","message":"暂无事件"})
  } else {
    json!({"type":"list","children":items})
  };
  Some(json!({"type":"view","root":root}))
}

mica_plugin_sdk::export_guest!(handle);
