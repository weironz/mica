//! Desktop L3 runtime host & Settings UI card for the optional `127.0.0.1`
//! local Web Clipper bridge (`mica_client::local_clipper`).
//!
//! Strictly compiled only on native desktop targets (`#[cfg(not(target_arch = "wasm32"))]`);
//! Web (`wasm32`) exposes zero-cost no-op stubs so browser builds never pull TCP code.

use nsh_core::prelude::*;

#[cfg(not(target_arch = "wasm32"))]
mod native {
  use crate::i18n::{t, text, tf};
  use std::sync::{Arc, Mutex, OnceLock};

  use mica_client::local_clipper::{
    DEFAULT_LOCAL_CLIPPER_PORT, LocalClipperBridge, ensure_local_clipper_token,
    is_local_clipper_enabled, local_clipper_port, rotate_local_clipper_token,
    set_local_clipper_enabled,
  };
  use mica_client::storage::VaultStore;
  use nsh_base::button;
  use nsh_core::element::set_clipboard_text;
  use nsh_core::prelude::*;

  use crate::mica_theme::palette;

  struct RuntimeState {
    vault: Option<VaultStore>,
    bridge: Option<LocalClipperBridge>,
  }

  static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();

  fn state() -> &'static Mutex<RuntimeState> {
    STATE.get_or_init(|| {
      Mutex::new(RuntimeState {
        vault: None,
        bridge: None,
      })
    })
  }

  pub fn init_for_app(vault: VaultStore, in_memory_test: bool) {
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    guard.vault = Some(vault.clone());
    if !in_memory_test && is_local_clipper_enabled(&vault) && guard.bridge.is_none() {
      let token = ensure_local_clipper_token(&vault);
      let port = local_clipper_port(&vault);
      if let Ok(bridge) = LocalClipperBridge::start(vault, token, port, None, None) {
        guard.bridge = Some(bridge);
      }
    }
  }

  #[derive(Clone)]
  struct BridgeStatus {
    enabled: bool,
    running_url: Option<String>,
    port: u16,
    token: String,
  }

  fn read_status() -> BridgeStatus {
    let guard = state().lock().unwrap_or_else(|e| e.into_inner());
    let Some(vault) = guard.vault.as_ref() else {
      return BridgeStatus {
        enabled: false,
        running_url: None,
        port: DEFAULT_LOCAL_CLIPPER_PORT,
        token: String::new(),
      };
    };
    let enabled = is_local_clipper_enabled(vault);
    let port = local_clipper_port(vault);
    let token = ensure_local_clipper_token(vault);
    let running_url = guard.bridge.as_ref().map(|b| b.base_url());
    BridgeStatus {
      enabled,
      running_url,
      port,
      token,
    }
  }

  fn toggle_bridge(enable: bool) -> Result<String, String> {
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    let Some(vault) = guard.vault.clone() else {
      return Err(t!("本地库未初始化").to_string());
    };
    set_local_clipper_enabled(&vault, enable)?;
    if enable {
      guard.bridge = None;
      let token = ensure_local_clipper_token(&vault);
      let port = local_clipper_port(&vault);
      let bridge = LocalClipperBridge::start(vault, token, port, None, Some(Arc::new(|_, _| {})))?;
      let url = bridge.base_url();
      guard.bridge = Some(bridge);
      Ok(tf!(
        "本地剪藏服务已启动：{url}",
        "Local clipper service started: {url}"
      ))
    } else {
      guard.bridge = None;
      Ok(t!("本地剪藏服务已停用").to_string())
    }
  }

  fn rotate_token() -> Result<String, String> {
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    let Some(vault) = guard.vault.clone() else {
      return Err(t!("本地库未初始化").to_string());
    };
    let fresh = rotate_local_clipper_token(&vault)?;
    if guard.bridge.is_some() {
      guard.bridge = None;
      let port = local_clipper_port(&vault);
      let bridge = LocalClipperBridge::start(vault, fresh, port, None, Some(Arc::new(|_, _| {})))?;
      guard.bridge = Some(bridge);
    }
    Ok(t!("已重置配对令牌，请同步更新浏览器扩展中的令牌").to_string())
  }

  pub fn settings_card(dm: Signal<bool>) -> AnyElement {
    let rev = signal(0u64);
    let notice = signal(String::new());

    view()
      .w_full()
      .p_4()
      .rounded(px(10.0))
      .border_1()
      .border_color(move || palette(dm.get()).border_subtle)
      .bg(move || palette(dm.get()).surface_raised)
      .gap_2()
      .child(
        text("浏览器剪藏本地桥接 (127.0.0.1)")
          .text_size(px(13.0))
          .font_weight(FontWeight::MEDIUM)
          .text_color(move || palette(dm.get()).text_primary),
      )
      .child(
        text("开启后允许本机 Mica Web Clipper 直连离线 SQLite 库，无需云端服务器。默认关闭，仅监听 127.0.0.1 并强制校验配对令牌。")
          .text_size(px(12.0))
          .text_color(move || palette(dm.get()).text_muted),
      )
      .child(dynamic(move || {
        let _ = rev.get();
        let st = read_status();
        let p = palette(dm.get());
        let addr_label = st
          .running_url
          .clone()
          .unwrap_or_else(|| format!("http://127.0.0.1:{}", st.port));
        let token_for_copy = st.token.clone();
        let next_enable = !st.enabled;

        let mut body = view()
          .w_full()
          .gap_2()
          .child(
            text(if st.running_url.is_some() {
              tf!("状态：运行中 · {addr_label}", "Status: running · {addr_label}")
            } else if st.enabled {
              tf!("状态：已开启（待重启生效）· {addr_label}", "Status: on (after restart) · {addr_label}")
            } else {
              tf!("状态：未启用 · 默认端口 {}", "Status: off · default port {}", st.port)
            })
            .text_size(px(12.0))
            .text_color(p.text_muted),
          )
          .child(
            view()
              .flex_row()
              .flex_wrap()
              .gap_2()
              .child(
                button()
                  .test_id("settings-local-clipper-toggle")
                  .px_3()
                  .py_1()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(p.border_strong)
                  .bg(p.surface_base)
                  .on_press(move || {
                    match toggle_bridge(next_enable) {
                      Ok(msg) | Err(msg) => notice.set(msg),
                    }
                    rev.set(rev.get_untracked().wrapping_add(1));
                  })
                  .child(
                    text(if st.enabled {
                      "停用本地桥接"
                    } else {
                      "启用本地桥接"
                    })
                    .text_size(px(12.0))
                    .text_color(p.text_primary),
                  ),
              )
              .child(
                button()
                  .test_id("settings-local-clipper-copy-token")
                  .px_3()
                  .py_1()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(p.border_strong)
                  .bg(p.surface_base)
                  .on_press(move || {
                    if token_for_copy.is_empty() {
                      notice.set(t!("令牌尚未就绪").to_string());
                    } else {
                      let tok = token_for_copy.clone();
                      spawn(async move {
                        let _ = set_clipboard_text(&tok).await;
                      });
                      notice.set(t!("已复制本机配对令牌到剪贴板").to_string());
                    }
                  })
                  .child(
                    text("复制配对令牌")
                      .text_size(px(12.0))
                      .text_color(p.text_primary),
                  ),
              )
              .child(
                button()
                  .test_id("settings-local-clipper-rotate-token")
                  .px_3()
                  .py_1()
                  .rounded(px(6.0))
                  .border_1()
                  .border_color(p.border_strong)
                  .bg(p.surface_base)
                  .on_press(move || {
                    match rotate_token() {
                      Ok(msg) | Err(msg) => notice.set(msg),
                    }
                    rev.set(rev.get_untracked().wrapping_add(1));
                  })
                  .child(
                    text("重置令牌")
                      .text_size(px(12.0))
                      .text_color(p.text_muted),
                  ),
              ),
          );

        let msg = notice.get();
        if !msg.is_empty() {
          body = body.child(text(msg).text_size(px(11.5)).text_color(p.text_muted));
        }
        body
      }))
      .into_element()
  }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn init_for_app(vault: mica_client::storage::VaultStore, in_memory_test: bool) {
  native::init_for_app(vault, in_memory_test);
}

#[cfg(target_arch = "wasm32")]
pub fn init_for_app(_vault: mica_client::storage::VaultStore, _in_memory_test: bool) {}

#[cfg(not(target_arch = "wasm32"))]
pub fn settings_card(dm: Signal<bool>) -> AnyElement {
  native::settings_card(dm)
}

#[cfg(target_arch = "wasm32")]
pub fn settings_card(_dm: Signal<bool>) -> AnyElement {
  view().into_element()
}
