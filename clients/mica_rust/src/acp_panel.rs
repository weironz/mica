//! Desktop-native ACP (Agent Client Protocol) local CLI Agent sidebar panel.
//!
//! Lets Desktop users chat with already-installed local ACP agents (Claude Code
//! ACP, Codex, OpenCode, Gemini CLI, or any custom ACP stdio command) directly
//! inside Mica, optionally attaching a per-turn ephemeral `127.0.0.1:0` MCP
//! proxy (`acp_proxy::EphemeralMcpProxy`) scoped to the active cloud workspace.
//!
//! Zero external crates; compiles cleanly on `wasm32` as a desktop-only notice.

use crate::i18n::{t, text, tf, ui};
use std::rc::Rc;

use mica_client::storage::VaultStore;
use nsh_base::{button, input};
use nsh_core::{
  SubmitBehavior,
  geometry::{px, relative},
  prelude::*,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{e2ee_views::E2eeAppState, mica_theme::palette};

const ACP_CONFIG_PREF_KEY: &str = "acpAgentConfigV1";

/// Built-in local ACP CLI agent preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpAgentPreset {
  pub id: &'static str,
  pub label: &'static str,
  pub command: &'static str,
  pub args: &'static [&'static str],
}

pub const ACP_AGENT_PRESETS: &[AcpAgentPreset] = &[
  AcpAgentPreset {
    id: "claude",
    label: "Claude Code (ACP)",
    command: "claude-agent-acp",
    args: &[],
  },
  AcpAgentPreset {
    id: "codex",
    label: "Codex CLI (ACP)",
    command: "codex",
    args: &["acp"],
  },
  AcpAgentPreset {
    id: "opencode",
    label: "OpenCode (ACP)",
    command: "opencode",
    args: &["acp"],
  },
  AcpAgentPreset {
    id: "gemini",
    label: "Gemini CLI (ACP)",
    command: "gemini",
    args: &["--experimental-acp"],
  },
];

/// Persisted user configuration for Desktop ACP local agent integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpAgentConfig {
  pub preset_id: String,
  #[serde(default)]
  pub custom_command: String,
  #[serde(default)]
  pub custom_args: String,
  /// Optional PAT used by the ephemeral per-turn loopback MCP proxy (`POST /mcp`).
  #[serde(default)]
  pub mcp_pat: String,
  /// Whether to attach the ephemeral loopback MCP server during `session/new`.
  #[serde(default = "default_true")]
  pub attach_workspace_mcp: bool,
}

fn default_true() -> bool {
  true
}

impl Default for AcpAgentConfig {
  fn default() -> Self {
    Self {
      preset_id: "claude".to_string(),
      custom_command: String::new(),
      custom_args: String::new(),
      mcp_pat: String::new(),
      attach_workspace_mcp: true,
    }
  }
}

pub fn load_acp_config(vault: &VaultStore) -> AcpAgentConfig {
  vault
    .get_pref(ACP_CONFIG_PREF_KEY)
    .and_then(|raw| serde_json::from_str(&raw).ok())
    .unwrap_or_default()
}

pub fn save_acp_config(vault: &VaultStore, cfg: &AcpAgentConfig) {
  if let Ok(json) = serde_json::to_string(cfg) {
    let _ = vault.set_pref(ACP_CONFIG_PREF_KEY, &json);
  }
}

/// Structured tool-operation receipt produced during an ACP turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpToolReceipt {
  pub tool_name: String,
  pub summary: String,
  pub ok: bool,
}

/// One conversational turn inside the ACP Agent panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpTurn {
  pub agent_label: String,
  pub prompt: String,
  pub reply: String,
  pub receipts: Vec<AcpToolReceipt>,
  pub error: Option<String>,
}

/// Reactive controller shared via `provide_context` so Command Palette & menus
/// can toggle the ACP panel without threading props through every shell layer.
#[derive(Clone, Copy)]
pub struct AcpPanelController {
  pub open: Signal<bool>,
}

impl Default for AcpPanelController {
  fn default() -> Self {
    Self::new()
  }
}

impl AcpPanelController {
  pub fn new() -> Self {
    Self {
      open: signal(false),
    }
  }

  pub fn open_panel(&self) {
    self.open.set(true);
  }
}

/// Resolve the executable + args for a given [`AcpAgentConfig`].
pub fn resolve_agent_command(
  cfg: &AcpAgentConfig,
) -> Result<(String, Vec<String>, String), String> {
  if cfg.preset_id == "custom" {
    let cmd = cfg.custom_command.trim().to_string();
    if cmd.is_empty() {
      return Err(t!("请先填写自定义 ACP Agent 可执行命令").to_string());
    }
    let args = cfg
      .custom_args
      .split_whitespace()
      .map(str::to_string)
      .collect();
    return Ok((cmd.clone(), args, cmd));
  }
  let preset = ACP_AGENT_PRESETS
    .iter()
    .find(|p| p.id == cfg.preset_id)
    .unwrap_or(&ACP_AGENT_PRESETS[0]);
  Ok((
    preset.command.to_string(),
    preset.args.iter().map(|s| (*s).to_string()).collect(),
    preset.label.to_string(),
  ))
}

/// Pure-Rust PATH probe checking whether an executable exists on the local host.
#[cfg(not(target_arch = "wasm32"))]
pub fn command_exists_in_path(cmd: &str) -> bool {
  let trimmed = cmd.trim();
  if trimmed.is_empty() {
    return false;
  }
  let path = std::path::Path::new(trimmed);
  if path.components().count() > 1 {
    return path.is_file();
  }
  let Some(paths) = std::env::var_os("PATH") else {
    return false;
  };
  #[cfg(target_os = "windows")]
  let exts: &[&str] = &["", ".exe", ".cmd", ".bat"];
  #[cfg(not(target_os = "windows"))]
  let exts: &[&str] = &[""];
  for dir in std::env::split_paths(&paths) {
    for ext in exts {
      let candidate = dir.join(format!("{trimmed}{ext}"));
      if candidate.is_file() {
        return true;
      }
    }
  }
  false
}

#[cfg(target_arch = "wasm32")]
pub fn command_exists_in_path(_cmd: &str) -> bool {
  false
}

/// Execute one ACP JSON-RPC 2.0 stdio turn against a local agent process,
/// optionally attaching an ephemeral loopback MCP proxy for the active workspace.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_acp_stdio_turn(
  cmd: &str,
  args: &[String],
  prompt: &str,
  mcp_server_entry: Option<serde_json::Value>,
) -> Result<(String, Vec<AcpToolReceipt>), String> {
  use std::io::{BufRead, BufReader, Write};
  use std::process::{Command, Stdio};

  let mut child = Command::new(cmd)
    .args(args)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .map_err(|e| {
      tf!(
        "无法启动本地 ACP Agent `{cmd}`：{e}（请确认已安装并在 PATH 中）",
        "Could not start the local ACP agent `{cmd}`: {e} (check that it is installed and on PATH)"
      )
    })?;

  let mut stdin = child
    .stdin
    .take()
    .ok_or_else(|| t!("无法打开 ACP Agent stdin").to_string())?;
  let stdout = child
    .stdout
    .take()
    .ok_or_else(|| t!("无法打开 ACP Agent stdout").to_string())?;
  let mut reader = BufReader::new(stdout);

  let send_msg =
    |w: &mut std::process::ChildStdin, val: &serde_json::Value| -> Result<(), String> {
      let mut line = val.to_string();
      line.push('\n');
      w.write_all(line.as_bytes())
        .and_then(|_| w.flush())
        .map_err(|e| {
          tf!(
            "向 ACP Agent 发送消息失败: {e}",
            "Could not send a message to the ACP agent: {e}"
          )
        })
    };

  // 1. initialize
  send_msg(
    &mut stdin,
    &serde_json::json!({
      "jsonrpc": "2.0",
      "id": 1,
      "method": "initialize",
      "params": {
        "protocolVersion": 1,
        "clientCapabilities": {}
      }
    }),
  )?;
  read_until_id(&mut reader, 1)?;

  // 2. session/new (attaching ephemeral loopback MCP server if enabled)
  let mcp_servers = mcp_server_entry.into_iter().collect::<Vec<_>>();
  let cwd = std::env::current_dir()
    .map(|p| p.display().to_string())
    .unwrap_or_else(|_| ".".to_string());
  send_msg(
    &mut stdin,
    &serde_json::json!({
      "jsonrpc": "2.0",
      "id": 2,
      "method": "session/new",
      "params": {
        "cwd": cwd,
        "mcpServers": mcp_servers
      }
    }),
  )?;
  let sess_resp = read_until_id(&mut reader, 2)?;
  let session_id = sess_resp
    .pointer("/result/sessionId")
    .and_then(serde_json::Value::as_str)
    .unwrap_or("default")
    .to_string();

  // 3. session/prompt
  send_msg(
    &mut stdin,
    &serde_json::json!({
      "jsonrpc": "2.0",
      "id": 3,
      "method": "session/prompt",
      "params": {
        "sessionId": session_id,
        "prompt": [{ "type": "text", "text": prompt }]
      }
    }),
  )?;

  let mut reply = String::new();
  let mut receipts: Vec<AcpToolReceipt> = Vec::new();
  let mut line = String::new();
  loop {
    line.clear();
    let n = reader.read_line(&mut line).unwrap_or(0);
    if n == 0 {
      break;
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
      continue;
    };
    if val.get("method").and_then(serde_json::Value::as_str) == Some("session/update")
      && let Some(update) = val.pointer("/params/update")
    {
      let kind = update
        .get("sessionUpdate")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
      if kind == "agent_message_chunk"
        && let Some(chunk) = update
          .pointer("/content/text")
          .and_then(serde_json::Value::as_str)
      {
        reply.push_str(chunk);
      } else if kind == "tool_call" || kind == "tool_call_update" {
        let title = update
          .get("title")
          .and_then(serde_json::Value::as_str)
          .or_else(|| update.get("name").and_then(serde_json::Value::as_str))
          .unwrap_or("tool");
        let status = update
          .get("status")
          .and_then(serde_json::Value::as_str)
          .unwrap_or("completed");
        if !receipts.iter().any(|r| r.tool_name == title) {
          receipts.push(AcpToolReceipt {
            tool_name: title.to_string(),
            summary: status.to_string(),
            ok: status != "failed" && status != "error",
          });
        }
      }
    }
    if val.get("id").and_then(serde_json::Value::as_i64) == Some(3) {
      if let Some(err) = val
        .pointer("/error/message")
        .and_then(serde_json::Value::as_str)
      {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err.to_string());
      }
      if reply.is_empty()
        && let Some(txt) = val
          .pointer("/result/outputText")
          .and_then(serde_json::Value::as_str)
      {
        reply.push_str(txt);
      }
      break;
    }
  }

  drop(stdin);
  let _ = child.kill();
  let _ = child.wait();
  if reply.trim().is_empty() {
    reply = t!("（Agent 已完成，未返回文本内容）").to_string();
  }
  Ok((reply, receipts))
}

#[cfg(not(target_arch = "wasm32"))]
fn read_until_id(
  reader: &mut std::io::BufReader<std::process::ChildStdout>,
  want_id: i64,
) -> Result<serde_json::Value, String> {
  use std::io::BufRead;
  let mut line = String::new();
  loop {
    line.clear();
    let n = reader.read_line(&mut line).map_err(|e| {
      tf!(
        "读取 ACP Agent 输出失败: {e}",
        "Could not read the ACP agent's output: {e}"
      )
    })?;
    if n == 0 {
      return Err(t!("ACP Agent 在握手完成前意外退出").to_string());
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
      continue;
    };
    if val.get("id").and_then(serde_json::Value::as_i64) == Some(want_id) {
      if let Some(err) = val
        .pointer("/error/message")
        .and_then(serde_json::Value::as_str)
      {
        return Err(err.to_string());
      }
      return Ok(val);
    }
  }
}

/// Props for the right-side Desktop ACP Agent drawer overlay.
pub struct AcpPanelProps {
  pub controller: AcpPanelController,
  pub app_owner: Owner,
  pub vault: Rc<VaultStore>,
  pub e2ee_state: E2eeAppState,
  pub active_origin: Signal<String>,
  pub active_workspace_id: Signal<Uuid>,
  pub server_url: Signal<String>,
  pub is_cloud_signed_in: Signal<bool>,
  pub dark_mode: Signal<bool>,
}

/// Toggleable right-side Desktop ACP Local Agent panel (`acp-agent-panel`).
pub fn acp_agent_panel(props: AcpPanelProps) -> impl IntoElement {
  let open = props.controller.open;
  let dm = props.dark_mode;
  let cfg_sig = signal(load_acp_config(&props.vault));
  let config_expanded = signal(false);
  let prompt_draft = signal(String::new());
  let busy = signal(false);
  let turns: Signal<Vec<AcpTurn>> = signal(Vec::new());
  let run_gen = signal(0u64);
  let vault_save = props.vault.clone();

  when(
    move || open.get(),
    move || {
      let vault_s = vault_save.clone();
      let e2ee = props.e2ee_state.clone();
      let active_origin = props.active_origin;
      let active_ws = props.active_workspace_id;
      let server_url = props.server_url;
      let signed_in = props.is_cloud_signed_in;
      let app_owner = props.app_owner;

      let send_prompt = Rc::new(move || {
        let q = prompt_draft.get_untracked().trim().to_string();
        if q.is_empty() || busy.get_untracked() {
          return;
        }
        let cfg = cfg_sig.get_untracked();
        let (cmd, args, label) = match resolve_agent_command(&cfg) {
          Ok(v) => v,
          Err(e) => {
            turns.update(|t| {
              t.push(AcpTurn {
                agent_label: "ACP".to_string(),
                prompt: q,
                reply: String::new(),
                receipts: Vec::new(),
                error: Some(e),
              })
            });
            return;
          }
        };

        let ws_id = active_ws.get_untracked();
        let is_e2ee = e2ee.is_workspace_encrypted(ws_id);
        let orig = active_origin.get_untracked();
        let srv = server_url.get_untracked();
        let is_signed = signed_in.get_untracked();

        prompt_draft.set(String::new());
        busy.set(true);
        let turn_gen = run_gen.get_untracked().wrapping_add(1);
        run_gen.set(turn_gen);

        #[cfg(target_arch = "wasm32")]
        {
          let _ = (cmd, args, is_e2ee, orig, srv, is_signed, app_owner);
          busy.set(false);
          turns.update(|t| {
            t.push(AcpTurn {
              agent_label: label,
              prompt: q,
              reply: String::new(),
              receipts: Vec::new(),
              error: Some(t!("本地 ACP Agent 仅支持桌面端 Mica。").to_string()),
            });
          });
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
          let (tx, rx) =
            std::sync::mpsc::channel::<Result<(String, Vec<AcpToolReceipt>), String>>();
          let prompt_bg = q.clone();
          let attach_mcp = cfg.attach_workspace_mcp;
          let pat = cfg.mcp_pat.clone();
          std::thread::spawn(move || {
            let _proxy_guard =
              if attach_mcp && crate::cloud_sync::is_cloud_origin(&orig) && is_signed {
                match crate::acp_proxy::EphemeralMcpProxy::start(
                  crate::acp_proxy::EphemeralProxyConfig {
                    upstream_origin: srv,
                    upstream_bearer: pat,
                    workspace_id: ws_id,
                    is_e2ee_workspace: is_e2ee,
                  },
                ) {
                  Ok(p) => Some(p),
                  Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                  }
                }
              } else {
                None
              };
            let mcp_entry = _proxy_guard.as_ref().map(|p| p.mcp_server_config());
            let res = run_acp_stdio_turn(&cmd, &args, &prompt_bg, mcp_entry);
            // `_proxy_guard` drops right here on turn completion!
            let _ = tx.send(res);
          });

          type AcpTurnResult = Result<(String, Vec<AcpToolReceipt>), String>;
          type SharedAcpRx =
            std::rc::Rc<std::cell::RefCell<Option<std::sync::mpsc::Receiver<AcpTurnResult>>>>;
          struct AcpPollCtx {
            app_owner: Owner,
            rx_shared: SharedAcpRx,
            run_gen: Signal<u64>,
            turn_gen: u64,
            busy: Signal<bool>,
            turns: Signal<Vec<AcpTurn>>,
            label: String,
            prompt: String,
          }
          fn poll_acp_result(ctx: AcpPollCtx) {
            if ctx.run_gen.get_untracked() != ctx.turn_gen {
              return;
            }
            let status = ctx.rx_shared.borrow().as_ref().map(|r| r.try_recv());
            match status {
              Some(Ok(res)) => {
                *ctx.rx_shared.borrow_mut() = None;
                ctx.busy.set(false);
                match res {
                  Ok((reply, receipts)) => ctx.turns.update(|t| {
                    t.push(AcpTurn {
                      agent_label: ctx.label,
                      prompt: ctx.prompt,
                      reply,
                      receipts,
                      error: None,
                    });
                  }),
                  Err(e) => ctx.turns.update(|t| {
                    t.push(AcpTurn {
                      agent_label: ctx.label,
                      prompt: ctx.prompt,
                      reply: String::new(),
                      receipts: Vec::new(),
                      error: Some(e),
                    });
                  }),
                }
              }
              Some(Err(std::sync::mpsc::TryRecvError::Empty)) => {
                let owner = ctx.app_owner;
                owner.run(move || {
                  drop(set_timeout(
                    std::time::Duration::from_millis(60),
                    move || {
                      poll_acp_result(ctx);
                    },
                  ));
                });
              }
              _ => {
                *ctx.rx_shared.borrow_mut() = None;
                ctx.busy.set(false);
              }
            }
          }
          poll_acp_result(AcpPollCtx {
            app_owner,
            rx_shared: std::rc::Rc::new(std::cell::RefCell::new(Some(rx))),
            run_gen,
            turn_gen,
            busy,
            turns,
            label,
            prompt: q,
          });
        }
      });

      let send_btn = send_prompt.clone();
      let send_enter = send_prompt.clone();

      view()
        .test_id("acp-agent-panel")
        .absolute()
        .top_0()
        .right_0()
        .bottom_0()
        .w(px(420.0))
        .max_w(relative(0.92))
        .z_index(48)
        .bg(move || palette(dm.get()).surface_overlay)
        .border_l_1()
        .border_color(move || palette(dm.get()).border_normal)
        .shadow_lg()
        .child(
          // Header
          view()
            .px_4()
            .py_3()
            .flex_row()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .child(
              view()
                .gap(px(2.0))
                .child(
                  text("本地 ACP Agent 助手")
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || palette(dm.get()).text_primary),
                )
                .child(
                  text("直连本机 CLI Agent · 单轮临时回环 MCP 代理")
                    .text_size(px(11.0))
                    .text_color(move || palette(dm.get()).text_muted),
                ),
            )
            .child(
              view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                  button()
                    .test_id("acp-config-toggle")
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(move || palette(dm.get()).border_subtle)
                    .on_press(move || config_expanded.set(!config_expanded.get_untracked()))
                    .child(
                      text("配置")
                        .text_size(px(11.5))
                        .text_color(move || palette(dm.get()).text_muted),
                    ),
                )
                .child(
                  button()
                    .test_id("acp-panel-close")
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .on_press(move || open.set(false))
                    .child(
                      text("✕")
                        .text_size(px(13.0))
                        .text_color(move || palette(dm.get()).text_muted),
                    ),
                ),
            ),
        )
        .child(when(
          move || config_expanded.get(),
          move || {
            let v_save = vault_s.clone();
            dynamic(move || {
              let cfg = cfg_sig.get();
              let p = palette(dm.get());
              let mut preset_row = view().w_full().flex_row().flex_wrap().gap_1();
              for preset in ACP_AGENT_PRESETS {
                let is_sel = cfg.preset_id == preset.id;
                let installed = command_exists_in_path(preset.command);
                let v_click = v_save.clone();
                let pid = preset.id.to_string();
                preset_row = preset_row.child(
                  button()
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(if is_sel { p.accent } else { p.border_normal })
                    .bg(if is_sel { p.accent_soft } else { p.surface_base })
                    .on_press(move || {
                      let mut next = cfg_sig.get_untracked();
                      next.preset_id = pid.clone();
                      save_acp_config(&v_click, &next);
                      cfg_sig.set(next);
                    })
                    .child(
                      text(if installed {
                        format!("● {}", preset.label)
                      } else {
                        preset.label.to_string()
                      })
                      .text_size(px(11.0))
                      .text_color(if is_sel { p.accent } else { p.text_primary }),
                    ),
                );
              }
              let v_pat = v_save.clone();
              let v_tog = v_save.clone();
              let attach_on = cfg.attach_workspace_mcp;
              view()
                .w_full()
                .p_3()
                .border_b_1()
                .border_color(p.border_subtle)
                .bg(p.surface_sunken)
                .gap_2()
                .child(preset_row)
                .child(
                  button()
                    .test_id("acp-attach-mcp-toggle")
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(if attach_on { p.accent } else { p.border_normal })
                    .bg(if attach_on { p.accent_soft } else { p.surface_base })
                    .on_press(move || {
                      let mut next = cfg_sig.get_untracked();
                      next.attach_workspace_mcp = !next.attach_workspace_mcp;
                      save_acp_config(&v_tog, &next);
                      cfg_sig.set(next);
                    })
                    .child(
                      text(if attach_on {
                        "✓ 启用单轮临时回环 MCP 代理（当前工作区限定）"
                      } else {
                        "○ 仅本地对话（不附加工作区 MCP）"
                      })
                      .text_size(px(11.5))
                      .text_color(if attach_on { p.accent } else { p.text_muted }),
                    ),
                )
                .child(
                  input()
                    .test_id("acp-pat-input")
                    .masked(true)
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(p.border_normal)
                    .bg(p.surface_base)
                    .text_size(px(11.5))
                    .text_color(p.text_primary)
                    .placeholder(ui("用于临时 MCP 代理的个人 API 令牌（mica_pat_…）"))
                    .value(move || cfg_sig.get().mcp_pat)
                    .on_change(move |v: &str| {
                      let mut next = cfg_sig.get_untracked();
                      next.mcp_pat = v.trim().to_string();
                      save_acp_config(&v_pat, &next);
                      cfg_sig.set(next);
                    }),
                )
            })
          },
        ))
        .child(
          // Conversation turns + Tool Operation Receipts
          scroll()
            .flex_1()
            .w_full()
            .p_4()
            .child(dynamic(move || {
              let list = turns.get();
              let p = palette(dm.get());
              if list.is_empty() {
                return view()
                  .py_6()
                  .gap_2()
                  .child(
                    text("无需配置云端 API Key，直接复用你本机已安装的 Claude Code / Codex / OpenCode / Gemini CLI。")
                      .text_size(px(12.5))
                      .text_color(p.text_muted),
                  )
                  .child(
                    text("开启「单轮临时回环 MCP 代理」后，Mica 会在每轮对话期间临时在 127.0.0.1 启动受工作区范围约束的只读/读写代理，轮次结束立即销毁。")
                      .text_size(px(11.5))
                      .text_color(p.text_faint),
                  );
              }
              let mut col = view().w_full().gap_3();
              for t in list {
                let mut card = view()
                  .w_full()
                  .p_3()
                  .rounded(px(8.0))
                  .border_1()
                  .border_color(p.border_subtle)
                  .bg(p.surface_raised)
                  .gap_2()
                  .child(
                    text(tf!("你：{}", "You: {}", t.prompt))
                      .text_size(px(12.5))
                      .font_weight(FontWeight::MEDIUM)
                      .text_color(p.text_primary),
                  );
                if !t.receipts.is_empty() {
                  let mut chips = view().w_full().flex_row().flex_wrap().gap_1();
                  for rc in t.receipts {
                    chips = chips.child(
                      view()
                        .px_2()
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(if rc.ok { p.accent_soft } else { p.danger_wash })
                        .child(
                          text(format!("{} · {}", rc.tool_name, rc.summary))
                            .text_size(px(10.5))
                            .text_color(if rc.ok { p.accent } else { p.danger }),
                        ),
                    );
                  }
                  card = card.child(chips);
                }
                if let Some(err) = t.error {
                  card = card.child(
                    text(tf!("错误：{err}", "Error: {err}"))
                      .text_size(px(12.0))
                      .text_color(p.danger),
                  );
                } else {
                  card = card.child(
                    text(t.reply)
                      .selectable(true)
                      .text_size(px(12.5))
                      .text_color(p.text_primary),
                  );
                }
                col = col.child(card);
              }
              col
            })),
        )
        .child(
          // Input footer
          view()
            .p_3()
            .border_t_1()
            .border_color(move || palette(dm.get()).border_subtle)
            .flex_row()
            .items_center()
            .gap_2()
            .child(
              input()
                .test_id("acp-prompt-input")
                .flex_1()
                .px_3()
                .py_2()
                .rounded(px(8.0))
                .border_1()
                .border_color(move || palette(dm.get()).border_normal)
                .bg(move || palette(dm.get()).surface_base)
                .text_size(px(13.0))
                .text_color(move || palette(dm.get()).text_primary)
                .placeholder(ui("向本地 ACP Agent 提问或下达整理任务…"))
                .submit_behavior(SubmitBehavior::Submit)
                .value(move || prompt_draft.get())
                .on_change(move |v: &str| prompt_draft.set(v.to_owned()))
                .on_submit(move |_: &str| send_enter()),
            )
            .child(
              button()
                .test_id("acp-send-btn")
                .disabled(move || busy.get())
                .px_3()
                .py_2()
                .rounded(px(8.0))
                .bg(move || palette(dm.get()).accent)
                .on_press(move || send_btn())
                .child(
                  text(move || if busy.get() { "运行中…" } else { "发送" })
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(nsh_core::color::Rgba {
                      r: 1.0,
                      g: 1.0,
                      b: 1.0,
                      a: 1.0,
                    }),
                ),
            ),
        )
    },
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn resolve_agent_command_supports_presets_and_custom_commands() {
    let def = AcpAgentConfig::default();
    let (cmd, args, _) = resolve_agent_command(&def).unwrap();
    assert_eq!(cmd, "claude-agent-acp");
    assert!(args.is_empty());

    let custom = AcpAgentConfig {
      preset_id: "custom".into(),
      custom_command: "my-acp-bin".into(),
      custom_args: "--stdio --fast".into(),
      ..Default::default()
    };
    let (c2, a2, _) = resolve_agent_command(&custom).unwrap();
    assert_eq!(c2, "my-acp-bin");
    assert_eq!(a2, vec!["--stdio", "--fast"]);

    let empty_custom = AcpAgentConfig {
      preset_id: "custom".into(),
      ..Default::default()
    };
    assert!(resolve_agent_command(&empty_custom).is_err());
  }
}
