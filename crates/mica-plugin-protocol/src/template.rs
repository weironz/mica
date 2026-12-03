//! Static Markdown templates use named, single-line text fields.
use std::collections::BTreeMap;

const MAX_FIELDS: usize = 12;
const MAX_TEMPLATE: usize = 128 * 1024;

#[derive(Debug)]
pub struct Template {
  parts: Vec<Part>,
  fields: Vec<String>,
}

#[derive(Debug)]
enum Part {
  Literal(String),
  Field(String),
}

impl Template {
  pub fn parse(source: &str) -> Result<Self, String> {
    if source.len() > MAX_TEMPLATE {
      return Err("模板超过 128 KiB".into());
    }
    let mut tail = source;
    let mut fields = Vec::new();
    let mut parts = Vec::new();
    while let Some((before, after)) = tail.split_once("{{") {
      parts.push(Part::Literal(before.into()));
      let (key, rest) = after.split_once("}}").ok_or("模板字段缺少结束标记")?;
      let key = key.trim();
      if key.is_empty()
        || key.chars().count() > 48
        || !key
          .chars()
          .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
      {
        return Err("模板字段名称无效".into());
      }
      if !fields.iter().any(|v| v == key) {
        if fields.len() == MAX_FIELDS {
          return Err("每个模板最多有 12 个表单字段".into());
        }
        fields.push(key.to_owned());
      }
      parts.push(Part::Field(key.into()));
      tail = rest;
    }
    parts.push(Part::Literal(tail.into()));
    Ok(Self { parts, fields })
  }

  pub fn fields(&self) -> &[String] {
    &self.fields
  }

  pub fn fill(&self, values: &BTreeMap<String, String>) -> Result<String, String> {
    let mut result = String::new();
    for part in &self.parts {
      match part {
        Part::Literal(s) => result.push_str(s),
        Part::Field(key) => {
          let value = values.get(key).ok_or_else(|| format!("请填写 {key}"))?;
          if value.trim().is_empty() || value.len() > 1024 || value.chars().any(char::is_control) {
            return Err(format!("{key} 需要 1 至 1024 字节的单行文字"));
          }
          result.push_str(value);
        }
      }
      if result.len() > MAX_TEMPLATE {
        return Err("填写后的模板超过 128 KiB".into());
      }
    }
    Ok(result)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  #[test]
  fn fields_are_ordered_deduplicated_and_expanded_once() {
    let t = Template::parse("# {{书名}}\n{{摘录}} · {{书名}}").unwrap();
    assert_eq!(t.fields(), &["书名", "摘录"]);
    let mut values = BTreeMap::from([
      ("书名".into(), "{{摘录}}".into()),
      ("摘录".into(), "阅读📚".into()),
    ]);
    assert_eq!(t.fill(&values).unwrap(), "# {{摘录}}\n阅读📚 · {{摘录}}");
    values.remove("书名");
    assert!(t.fill(&values).is_err());
  }
  #[test]
  fn malformed_and_oversized_forms_fail() {
    for raw in ["{{", "{{ }}", "{{a/b}}", "{{x\ny}}"] {
      assert!(Template::parse(raw).is_err());
    }
    let source: String = (0..13).map(|n| format!("{{{{f{n}}}}}")).collect();
    assert!(Template::parse(&source).is_err());
    assert!(Template::parse(&"a".repeat(MAX_TEMPLATE + 1)).is_err());
  }
}
