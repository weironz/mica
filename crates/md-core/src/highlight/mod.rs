//! Code-block syntax highlighting: the one tokenizer behind the editor (desktop,
//! Web wasm), the share page and the HTML export (gh#178).
//!
//! It used to live in the client, so the editor coloured
//! code and every exported or shared page showed it flat — two products from one
//! document. Now the grammars are data (`languages.json`) and the scanner is
//! here; the client only maps a [`Role`] to a palette colour.
//!
//! The grammars' structural rules are JavaScript regex sources (that is where
//! they came from, and the parity fixture pins the behaviour they had there),
//! run by a small JS-semantics matcher (`regex.rs`).
//!
//! Offsets are UTF-16 code units, the unit of the editor's text model and of
//! every other offset the engine hands out.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::Value;

mod regex;
use regex::Regex;

/// What a highlighted token IS; the caller picks the colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
  /// A language keyword.
  Keyword,
  /// A string literal.
  String,
  /// A comment.
  Comment,
  /// A numeric literal.
  Number,
  /// A call, tag, selector or similar "named thing".
  Function,
  /// A mapping key / property name.
  Key,
}

impl Role {
  /// Stable short name (`keyword`, `string`, …), also the HTML class suffix.
  pub fn as_str(self) -> &'static str {
    match self {
      Role::Keyword => "keyword",
      Role::String => "string",
      Role::Comment => "comment",
      Role::Number => "number",
      Role::Function => "function",
      Role::Key => "key",
    }
  }
}

/// One coloured run, in UTF-16 code units; text between tokens is plain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeToken {
  /// Start offset (UTF-16, inclusive).
  pub start: u32,
  /// End offset (UTF-16, exclusive).
  pub end: u32,
  /// What the run is.
  pub role: Role,
}

struct Grammar {
  keywords: HashSet<String>,
  line_comments: Vec<Vec<char>>,
  block_comments: bool,
  strings: Vec<char>,
  case_insensitive: bool,
  rules: Vec<Rule>,
}

struct Rule {
  pattern: Regex,
  role: Role,
  lead_only: bool,
}

struct Data {
  languages: Vec<String>,
  aliases: HashMap<String, String>,
  grammars: HashMap<String, Grammar>,
}

/// Walks the parsed `Value` by hand: serde-derived loaders for these shapes
/// cost the Web bundle ~20 KB for a one-time read of a file we ship.
fn data() -> &'static Data {
  static DATA: OnceLock<Data> = OnceLock::new();
  DATA.get_or_init(|| {
    let raw: Value =
      serde_json::from_str(include_str!("languages.json")).expect("languages.json is valid");
    let strs = |v: &Value| -> Vec<String> {
      v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
    };
    let flag = |v: &Value| v.as_bool().unwrap_or(false);
    let role = |name: &str| match name {
      "keyword" => Role::Keyword,
      "string" => Role::String,
      "comment" => Role::Comment,
      "number" => Role::Number,
      "function" => Role::Function,
      "key" => Role::Key,
      other => panic!("unknown highlight role {other:?}"),
    };
    let object = |v: &Value| v.as_object().cloned().unwrap_or_default();
    let grammars = object(&raw["grammars"])
      .into_iter()
      .map(|(name, g)| {
        let rules = g["rules"]
          .as_array()
          .into_iter()
          .flatten()
          .map(|r| {
            let pattern = r["pattern"].as_str().unwrap_or_default();
            Rule {
              pattern: Regex::new(pattern, false)
                .unwrap_or_else(|e| panic!("bad highlight rule {pattern:?}: {e}")),
              role: role(r["role"].as_str().unwrap_or_default()),
              lead_only: flag(&r["lead_only"]),
            }
          })
          .collect();
        let grammar = Grammar {
          keywords: strs(&g["keywords"]).into_iter().collect(),
          line_comments: strs(&g["line_comments"])
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| p.chars().collect())
            .collect(),
          block_comments: flag(&g["block_comments"]),
          strings: strs(&g["strings"])
            .iter()
            .filter_map(|s| s.chars().next())
            .collect(),
          case_insensitive: flag(&g["case_insensitive"]),
          rules,
        };
        (name, grammar)
      })
      .collect();
    let aliases = object(&raw["aliases"])
      .into_iter()
      .filter_map(|(k, v)| Some((k, v.as_str()?.to_string())))
      .collect();
    Data {
      languages: strs(&raw["languages"]),
      aliases,
      grammars,
    }
  })
}

// ---------------------------------------------------------------------------
// Languages
// ---------------------------------------------------------------------------

/// The language choices offered for a code block, `auto` and `plaintext` first.
pub fn code_languages() -> &'static [String] {
  &data().languages
}

/// The canonical name for a fence label / picker choice: `py` → `python`.
/// Unknown names pass through (trimmed, lowercased) and simply won't highlight.
pub fn canonical_code_language(name: &str) -> String {
  let n = dart_trim(name).to_lowercase();
  match data().aliases.get(&n) {
    Some(canonical) => canonical.clone(),
    None => n,
  }
}

/// The effective language: the explicit choice, or the detected one when the
/// choice is empty or `auto`.
pub fn resolve_code_language(code: &str, selected: Option<&str>) -> String {
  let choice = canonical_code_language(selected.unwrap_or(""));
  if !choice.is_empty() && choice != "auto" {
    return choice;
  }
  detect_code_language(code)
}

fn is_dart_ws(c: char) -> bool {
  matches!(c,
    '\u{9}'..='\u{D}' | ' ' | '\u{85}' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}'
    | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}')
}

fn dart_trim(s: &str) -> &str {
  s.trim_matches(is_dart_ws)
}

// ---------------------------------------------------------------------------
// Tokenizer
// ---------------------------------------------------------------------------

/// Highlight `code` as `language` (any spelling [`canonical_code_language`]
/// accepts). Unknown languages and `plaintext` yield no tokens.
pub fn highlight_code(code: &str, language: &str) -> Vec<CodeToken> {
  let name = canonical_code_language(language);
  if name == "plaintext" {
    return Vec::new();
  }
  let Some(lang) = data().grammars.get(&name) else {
    return Vec::new();
  };
  tokenize(code, lang)
}

fn starts_with(c: &[char], i: usize, pat: &[char]) -> bool {
  c.get(i..i + pat.len()) == Some(pat)
}

fn tokenize(code: &str, lang: &Grammar) -> Vec<CodeToken> {
  let c: Vec<char> = code.chars().collect();
  let n = c.len();
  // UTF-16 offset of every char index (and of the end).
  let mut u16_at = Vec::with_capacity(n + 1);
  let mut unit = 0u32;
  for ch in &c {
    u16_at.push(unit);
    unit += ch.len_utf16() as u32;
  }
  u16_at.push(unit);
  let mut out = Vec::new();
  let mut emit = |from: usize, to: usize, role: Role| {
    out.push(CodeToken {
      start: u16_at[from],
      end: u16_at[to],
      role,
    });
  };
  let mut i = 0usize;
  let mut line_lead = true;

  while i < n {
    let ch = c[i];
    let at_lead = line_lead;
    if ch == '\n' {
      line_lead = true;
    } else if ch != ' ' && ch != '\t' && ch != '-' {
      line_lead = false;
    }

    // Structural rules first: an HTML `<!-- -->` beats the string scanner on
    // the quotes inside it; a JSON key is claimed before it is just a string.
    let rule = lang.rules.iter().find_map(|rule| {
      if rule.lead_only && !at_lead {
        return None;
      }
      rule
        .pattern
        .match_at(&c, i)
        .filter(|&end| end > i)
        .map(|end| (end, rule.role))
    });
    if let Some((end, role)) = rule {
      emit(i, end, role);
      i = end;
      line_lead = false;
      continue;
    }

    if lang.block_comments && starts_with(&c, i, &['/', '*']) {
      let stop = (i + 2..n.saturating_sub(1))
        .find(|&j| c[j] == '*' && c[j + 1] == '/')
        .map_or(n, |j| j + 2);
      emit(i, stop, Role::Comment);
      i = stop;
      continue;
    }

    if lang.line_comments.iter().any(|p| starts_with(&c, i, p)) {
      let stop = (i..n).find(|&j| c[j] == '\n').unwrap_or(n);
      emit(i, stop, Role::Comment);
      i = stop;
      continue;
    }

    if lang.strings.contains(&ch) {
      let mut j = i + 1;
      while j < n {
        if c[j] == '\\' {
          j += 2;
          continue;
        }
        if c[j] == ch {
          j += 1;
          break;
        }
        if c[j] == '\n' {
          break; // unterminated: stop at the line end
        }
        j += 1;
      }
      let j = j.min(n);
      emit(i, j, Role::String);
      i = j;
      continue;
    }

    if ch.is_ascii_digit() {
      let mut j = i + 1;
      while j < n && (c[j].is_ascii_hexdigit() || matches!(c[j], 'x' | 'X' | '.' | '_')) {
        j += 1;
      }
      emit(i, j, Role::Number);
      i = j;
      continue;
    }

    if ch.is_ascii_alphabetic() || ch == '_' {
      let mut j = i + 1;
      while j < n && (c[j].is_ascii_alphanumeric() || c[j] == '_') {
        j += 1;
      }
      let word: String = c[i..j].iter().collect();
      let keyword = if lang.case_insensitive {
        lang.keywords.contains(&word.to_ascii_lowercase())
      } else {
        lang.keywords.contains(&word)
      };
      if keyword {
        emit(i, j, Role::Keyword);
      } else if j < n && c[j] == '(' {
        emit(i, j, Role::Function);
      }
      i = j;
      continue;
    }

    i += 1; // plain
  }
  out
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// Cap language-detection input so pasting 500 KiB logs never stalls regex
/// heuristics: at most 8 KiB (UTF-8 char-boundary safe) and at most 120 lines.
const MAX_DETECT_BYTES: usize = 8 * 1024;
const MAX_DETECT_LINES: usize = 120;

fn detect_sample(code: &str) -> &str {
  let mut end = code.len().min(MAX_DETECT_BYTES);
  while end > 0 && !code.is_char_boundary(end) {
    end -= 1;
  }
  let head = &code[..end];
  let mut newlines = 0usize;
  for (idx, b) in head.bytes().enumerate() {
    if b == b'\n' {
      newlines += 1;
      if newlines >= MAX_DETECT_LINES {
        return &head[..idx];
      }
    }
  }
  head
}

/// Lock-free per-callsite compiled detection pattern. Each invocation site gets
/// its own `static OnceLock<Regex>`, eliminating global `Mutex` contention
/// during concurrent server-side `export_html` calls.
macro_rules! re {
  ($src:literal, $multiline:literal) => {{
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
      Regex::new($src, $multiline)
        .unwrap_or_else(|e| panic!("bad detection pattern {:?}: {e}", $src))
    })
  }};
}

macro_rules! has {
  ($chars:expr, $p:literal) => {
    re!($p, false).is_match($chars)
  };
}

macro_rules! has_line {
  ($chars:expr, $p:literal) => {
    re!($p, true).is_match($chars)
  };
}

/// The language whose *structural syntax* the code plainly uses, or `None`
/// when nothing is conclusive.
///
/// Much stricter than [`detect_code_language`]: every signature is syntax that
/// would be an error in most other languages. Used to overrule the language a
/// *pasted* fence claims about itself, so a false positive silently mislabels
/// someone's code; `None` is always the safe answer.
pub fn strong_language_signature(code: &str) -> Option<&'static str> {
  let sample = detect_sample(code);
  signature(&sample.chars().collect::<Vec<_>>())
}

fn signature(code: &[char]) -> Option<&'static str> {
  // A shebang says what the file IS.
  if has_line!(code, r"^#!.*\b(bash|sh|zsh|ksh)\b") {
    return Some("bash");
  }
  if has_line!(code, r"^#!.*\bpython[\d.]*\b") {
    return Some("python");
  }
  if has_line!(code, r"^#!.*\bnode\b") {
    return Some("javascript");
  }
  // `def f(...):` / `class C(...):` / `elif`: a colon-terminated block header.
  if has_line!(
    code,
    r"^\s*(?:async\s+)?def\s+\w+\s*\([^)]*\)\s*(?:->[^:]+)?:"
  ) || has_line!(code, r"^\s*elif\s+.+:\s*$")
    || has_line!(code, r"^\s*class\s+\w+\s*(?:\([\w., ]*\))?\s*:\s*$")
  {
    return Some("python");
  }
  if has_line!(code, r"\bfn\s+\w+\s*(?:<[^>]*>)?\s*\([^)]*\)")
    && (has_line!(code, r"\blet\s+mut\b")
      || has_line!(code, r"\w+!\s*\(")
      || has_line!(code, r"->\s*\w"))
  {
    return Some("rust");
  }
  if has_line!(code, r"^\s*package\s+\w+\s*$") && has_line!(code, r"^\s*func\s+\w+\s*\(") {
    return Some("go");
  }
  // Deliberately absent: `#include` (C and C++ share it) and `public class`
  // (C#, Java, Kotlin): a signature that can't name ONE language isn't one.
  None
}

/// Heuristic language detection from content signatures; `plaintext` when
/// nothing fits.
pub fn detect_code_language(code: &str) -> String {
  detect(code).to_string()
}

fn detect(c: &str) -> &'static str {
  if c.is_empty() {
    return "plaintext";
  }
  let c = detect_sample(c);
  let chars: Vec<char> = c.chars().collect();

  if let Some(strong) = signature(&chars) {
    return strong;
  }

  // Shell, tier A: a session PROMPT or a HERE-DOC is shell-exclusive, so it is
  // checked before the weaker keyword heuristics. Command NAMES are not
  // consulted: keying on them is how highlighters over-claim bash on prose.
  if has_line!(&chars, r"[\w.-]+@[\w.-]+:[^\n]*[$#%]")
    || has_line!(&chars, r"^\s*\[[^\]]+\]:?\s*[$#%]\s")
    || has_line!(&chars, r#"<<-?\s*[\x27"]?\w+\s*$"#)
  {
    return "bash";
  }

  if has!(&chars, r"^\s*<\?xml")
    || has!(&chars, r"<\w+[^>]*>.*</\w+>")
    || has!(&chars, r"<!DOCTYPE")
  {
    return "html";
  }
  // CSS before YAML: a rule body's `prop: value;` lines look like YAML keys.
  if has!(&chars, r"\{[^{}]*[\w-]+\s*:\s*[^;{}]+;")
    || has_line!(&chars, r"^\s*@(?:media|import|keyframes|font-face)\b")
  {
    return "css";
  }
  // YAML: `key:` at the head of a line IS the language. Two of them, or a
  // document marker. Above Python's weak rules: a compose file's
  // `command: python -c "print(1)"` must not read as Python.
  if has_line!(&chars, r"^---\s*$")
    || re!(r"^[ \t]*-?[ \t]*[\w.-]+:(?:[ \t]|$)", true).count(&chars) >= 2
  {
    return "yaml";
  }
  if has!(&chars, r"\bfn\s+\w+")
    && (c.contains("->") || c.contains("let mut") || c.contains("println!"))
  {
    return "rust";
  }
  if has!(&chars, r"\bfunc\s+\w+") || has!(&chars, r"\bpackage\s+main") || c.contains(":=") {
    return "go";
  }
  if has!(&chars, r"\bdef\s+\w+\s*\(")
    || has!(&chars, r"^\s*import\s+\w+\s*$")
    || c.contains("print(")
  {
    return "python";
  }
  if c.contains("#include") || has!(&chars, r"\bstd::") {
    return if c.contains("std::") || c.contains("template") {
      "cpp"
    } else {
      "c"
    };
  }
  if has!(
    &chars,
    r"\b(public|private)\s+(static\s+)?(class|void|int)\b"
  ) || c.contains("System.out")
  {
    return "java";
  }
  if has!(&chars, r"\b(SELECT|INSERT|UPDATE|DELETE|CREATE)\b") {
    return "sql";
  }
  if has!(&chars, r"\b(const|let|var|function)\b") && (c.contains("=>") || c.contains("){")) {
    let typed = c.contains(": ")
      && (c.contains("interface ") || c.contains(": string") || c.contains(": number"));
    return if typed { "typescript" } else { "javascript" };
  }
  if has!(&chars, r"\bvoid\s+main\b") || c.contains("Widget build(") {
    return "dart";
  }
  // System & application logs (syslog / journalctl / dmesg / ISO8601 structured logs).
  // Checked before the leading-`[` JSON heuristic so `dmesg` (`[Fri Dec 25 ...]` or
  // `[ 12.345678]`) is never misclassified as JSON.
  let is_log = re!(
    r"^(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+\d{1,2}\s+\d{2}:\d{2}:\d{2}\s+\S+\s+[\w.-]+(?:\[\d+\])?:",
    true
  )
  .count(&chars)
    >= 2
    || has_line!(
      &chars,
      r"^\[(?:(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)\s+)?(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+\d{1,2}\s+\d{2}:\d{2}:\d{2}(?:\s+\d{4})?\]\s+\S"
    )
    || re!(r"^\[\s*\d+\.\d{3,6}\]\s+\S", true).count(&chars) >= 2
    || re!(
      r"^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?:Z|[+-]\d{2}:?\d{2})?\s+(?:\[?(?:INFO|WARN|WARNING|ERROR|ERR|FATAL|DEBUG|TRACE|CRIT|CRITICAL)\]?|\S+\s+\[?(?:INFO|WARN|WARNING|ERROR|ERR|FATAL|DEBUG|TRACE)\]?)",
      true
    )
    .count(&chars)
      >= 2;
  if is_log {
    return "log";
  }

  let lead = c.trim_start_matches(is_dart_ws);
  if lead.starts_with('{') || lead.starts_with('[') {
    return "json";
  }

  // Shell, tiers B/C: weaker syntax, checked LAST so real Python/Ruby/Perl/JS
  // (`#` comments, `$` sigils, template literals, backticks) win first. A
  // strong signal stands alone; weak ones need two together.
  let strong_shell = has!(&chars, r"\|\s*(?:sudo\s+)?(?:ba|z|k)?sh\b")
    || has!(
      &chars,
      r"\|\s*(?:grep|awk|sed|xargs|head|tail|sort|uniq|wc|cut|tr|tee|less)\b"
    )
    || has_line!(&chars, r"^\s*(?:sudo\s+)?(?:ba|z|k)?sh\s+-[a-z]*c\s")
    || has_line!(
      &chars,
      r"^\s*(?:sudo\s+)?(?:docker\s+(?:pull|push|run|exec|build|ps|images|logs|stop|rm|rmi|compose|network|volume|inspect)\b|kubectl\s+(?:get|apply|delete|describe|logs|exec|port-forward|config|rollout|scale|top|cordon|drain)\b|systemctl\s+(?:start|stop|restart|reload|status|enable|disable|daemon-reload|is-active)\b|apt(?:-get)?\s+(?:update|upgrade|install|remove|purge|autoremove)\b|yum\s+(?:install|update|remove)\b|dnf\s+(?:install|update|remove)\b|git\s+(?:clone|pull|push|fetch|checkout|switch|commit|merge|rebase|status|diff|log|add|branch|tag|stash|init)\b|helm\s+(?:install|upgrade|uninstall|repo|list|template)\b|pip3?\s+(?:install|uninstall|freeze|list)\b|npm\s+(?:install|i|run|ci|test|build)\b|cargo\s+(?:build|test|run|check|clippy|fmt|add|install)\b|sudo\s+(?:usermod|dpkg|rpm|chmod|chown|mkdir|rm|cp|mv|ln|mount|umount|ip|iptables|ufw|sysctl|journalctl|service|crontab|visudo|tee)\b)"
    )
    || has!(&chars, r"2>&1")
    || has!(&chars, r">\s*/dev/null")
    || has!(&chars, r"&>")
    || has!(&chars, r"\$\(\(")
    || has!(&chars, r"<<<")
    || has!(&chars, r"\$\{[#!]?\w+(?:\[[^\]]*\]|:[-=+?]|##?|%%?|/)")
    || (has_line!(&chars, r"^\s*(?:if|elif|for|while|until|case)\b")
      && has!(&chars, r"\b(?:fi|done|esac)\b"));
  if strong_shell {
    return "bash";
  }

  let mut weak = 0;
  // `$(cmd)` (not `$((`) or a backtick run with no `$` inside (not a template).
  if has!(&chars, r"\$\((?!\()") || has!(&chars, r"`[^`\n$]+`") {
    weak += 1;
  }
  if has!(&chars, r"\s(?:&&|\|\|)\s") {
    weak += 1;
  }
  if has_line!(&chars, r"^\s*(?:export|source|local|readonly)\s+\w") {
    weak += 1;
  }
  // VAR=value with no spaces (Python/Ruby space it); `==` is a comparison.
  if has_line!(&chars, r"^\s*[A-Za-z_]\w*=(?!=)\S") {
    weak += 1;
  }
  if has!(&chars, r"\becho\s+") {
    weak += 1;
  }
  // A gated command list: ONE signal, only next to a shell operator.
  if (has!(&chars, r"[|]")
    || has!(&chars, r"\s&&\s")
    || has!(&chars, r">")
    || has_line!(&chars, r"\\\s*$"))
    && has_line!(
      &chars,
      r"^\s*(?:sudo|apt|apt-get|yum|dnf|systemctl|service|journalctl|docker|kubectl|helm|git|curl|wget|ssh|scp|rsync|chmod|chown|nvidia-smi|dcgmi|pip3?|python3?)\b"
    )
  {
    weak += 1;
  }
  if weak >= 2 {
    return "bash";
  }
  "plaintext"
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn every_grammar_compiles() {
    assert!(data().grammars.len() > 40);
    let hcl = highlight_code(
      "resource \"aws_instance\" \"gpu\" {\n  count = 2\n}",
      "terraform",
    );
    assert!(hcl.iter().any(|t| t.role == Role::Keyword));
    assert!(hcl.iter().any(|t| t.role == Role::Key));
    let prom = highlight_code("sum by (gpu) (rate(dcgm_gpu_util[5m]))", "promql");
    assert!(prom.iter().any(|t| t.role == Role::Keyword));
    assert!(prom.iter().any(|t| t.role == Role::Number));
    let cuda = highlight_code(
      "__global__ void gemm() { kernel<<<grid, block>>>(); }",
      "cuda",
    );
    assert!(cuda.iter().any(|t| t.role == Role::Keyword));
    assert!(cuda.iter().any(|t| t.role == Role::Function));
  }

  #[test]
  fn offsets_are_utf16() {
    let t = highlight_code("// é😀\nlet", "javascript");
    assert_eq!(
      t[0],
      CodeToken {
        start: 0,
        end: 6,
        role: Role::Comment
      }
    );
    assert_eq!(
      t[1],
      CodeToken {
        start: 7,
        end: 10,
        role: Role::Keyword
      }
    );
  }

  #[test]
  fn detects_common_shell_commands_without_false_positiving_on_prose() {
    assert_eq!(
      detect_code_language(
        "curl -fsSL https://get.docker.com | sh\nsudo usermod -aG docker $USER\nnewgrp docker"
      ),
      "bash"
    );
    assert_eq!(
      detect_code_language(r#"bash -c "$(curl -sL https://get.containerlab.dev)""#),
      "bash"
    );
    assert_eq!(
      detect_code_language("docker pull quay.io/frrouting/frr:latest"),
      "bash"
    );
    assert_eq!(
      detect_code_language("kubectl get pods -n kube-system"),
      "bash"
    );
    // Plain prose mentioning tool names or short ambiguous phrases stay plaintext.
    assert_eq!(
      detect_code_language("docker is a container runtime"),
      "plaintext"
    );
    assert_eq!(
      detect_code_language("git helps teams collaborate"),
      "plaintext"
    );
    assert_eq!(detect_code_language("containerlab version"), "plaintext");
  }

  #[test]
  fn detects_and_highlights_syslog_dmesg_and_iso_logs() {
    let syslog = "\
=== boot -11 (2026-09-23 18:10:28) ===
Sep 23 18:10:29 b300-25 kernel: nvme nvme5: pci function 0001:8f:00.0
# 全部 10 块盘（nvme0..nvme9）均为 129/0/0 default/read/poll queues
Oct 08 06:33:16 b300-25 kernel: nvme nvme2: controller is down; will reset: CSTS=0x3, PCI_STATUS=0x10
Oct 08 06:33:16 b300-25 udisksd[220785]: Error performing housekeeping for drive /org/freedesktop/UDisks2/drives/SAMSUNG";
    assert_eq!(detect_code_language(syslog), "log");

    let tokens = highlight_code(syslog, "log");
    assert!(tokens.iter().any(|t| t.role == Role::Comment));
    assert!(tokens.iter().any(|t| t.role == Role::Keyword));
    assert!(tokens.iter().any(|t| t.role == Role::Function));
    assert!(tokens.iter().any(|t| t.role == Role::Key));
    assert!(tokens.iter().any(|t| t.role == Role::String));
    assert!(tokens.iter().any(|t| t.role == Role::Number));

    let dmesg_t = "\
[Fri Dec 25 16:59:52 2026] pci 0001:8f:00.0: [144d:a80a] type 00 class 0x010802 PCIe Endpoint
[Fri Dec 25 16:59:52 2026] pci 0001:8f:00.0: enabling Extended Tags";
    assert_eq!(detect_code_language(dmesg_t), "log");

    let iso_log = "\
2026-12-26T01:10:00Z INFO api-server started
2026-12-26T01:10:05Z ERROR db pool timeout";
    assert_eq!(detect_code_language(iso_log), "log");
  }

  #[test]
  fn huge_input_is_truncated_safely_at_utf8_and_line_bounds() {
    // 500 KiB multi-byte UTF-8 text where byte 8192 falls inside a 3-byte char.
    let mut big_utf8 = "中".repeat(170_000);
    big_utf8.push_str("\ndef late_python_fn(x):\n  return x\n");
    assert_eq!(detect_code_language(&big_utf8), "plaintext");
    assert_eq!(strong_language_signature(&big_utf8), None);

    // 500 KiB log still detects as `log` from the first 8 KiB / 120 lines.
    let line = "2026-12-26T01:10:00Z INFO worker processed batch ok\n";
    let huge_log = line.repeat(10_000);
    assert!(huge_log.len() > 500_000);
    assert_eq!(detect_code_language(&huge_log), "log");

    // Signature beyond 120 lines is ignored by the sample window.
    let mut many_lines = "plain line\n".repeat(130);
    many_lines.push_str("def late_fn(x):\n  return x\n");
    assert_eq!(strong_language_signature(&many_lines), None);
    assert_eq!(detect_code_language(&many_lines), "plaintext");
  }
}
