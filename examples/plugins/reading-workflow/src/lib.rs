use mica_plugin_sdk::serde_json::{Value, json};

fn handle(request: &Value) -> Option<Value> {
  let command = request.get("contribution")?.as_str()?;
  let input = request.get("input")?;
  match command {
    "quote-selection" => {
      let quote = input["selection_markdown"].as_str().unwrap_or("").trim_end();
      if quote.is_empty() {
        return Some(json!({"type": "error", "message": "请先选中一段摘录"}));
      }
      let markdown = quote.lines().map(|line|format!("> {line}")).collect::<Vec<_>>().join("\n");
      Some(json!({"type":"replace_selection","target":input["target"],"markdown":markdown}))
    }
    "append-reflection" => Some(json!({"type":"append_markdown","target":input["target"],"markdown":"## 阅读感想\n\n- " })),
    "create-reading-page" => {
      let Some(folder) = input["folder"].as_str() else {
        return Some(json!({"type":"error","message":"请先选择用于保存读书笔记的文件夹"}));
      };
      Some(json!({"type":"create_page","folder":folder,"title":"读书笔记","markdown":"## 摘录\n\n## 阅读感想"}))
    }
    _ => None
  }
}

mica_plugin_sdk::export_guest!(handle);
