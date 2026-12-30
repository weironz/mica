//! Application-level import/export & cross-workspace transfer orchestration.
//!
//! Extracted from `lib.rs` so file-dialog export/import wiring and recursive
//! cross-workspace subtree transfer stay cohesive and keep `lib.rs` well below
//! the 4,000-line soft size gate.

use crate::i18n::{t, tf};
use std::{
  cell::RefCell,
  collections::{HashMap, HashSet},
  rc::Rc,
};

use mica_client::{PageTreeModel, TransferViewsRequest};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::{
  WorkspaceEntry, cloud_sync, collect_all_views,
  e2ee_views::E2eeAppState,
  editor_bridge::MicaDocumentBridge,
  net::CloudConnector,
  storage::{DEFAULT_ORIGIN, VaultStore},
  transfer::{self, ArchiveExportFormat, ImportedPageSpec},
  transfer_dialog::{
    DestinationPick, TransferConfirmFn, TransferDestination, TransferDestinationNode,
    TransferDialogState, TransferLoadTreeFn, TransferPreviewFn, TransferPreviewReport,
  },
};

const LOCKED_E2EE_EXPORT_MSG: &str =
  "🔒 加密工作区已锁定，请先输入恢复码或完成设备配对解锁后再导出明文备份";

pub(crate) struct AppTransferContext {
  pub(crate) app_owner: Owner,
  pub(crate) vault: Rc<VaultStore>,
  pub(crate) bridge: Rc<MicaDocumentBridge>,
  pub(crate) tree: Rc<RefCell<PageTreeModel>>,
  pub(crate) docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
  pub(crate) active_doc: Signal<Option<Uuid>>,
  pub(crate) active_origin: Signal<String>,
  pub(crate) active_title: Signal<String>,
  pub(crate) active_workspace_id: Signal<Uuid>,
  pub(crate) workspace_name: Signal<String>,
  pub(crate) workspaces: Signal<Vec<WorkspaceEntry>>,
  pub(crate) export_preview: Signal<String>,
  pub(crate) e2ee_state: E2eeAppState,
  pub(crate) cloud_session: cloud_sync::CloudSessionHandles,
  pub(crate) import_progress: crate::import_progress::ImportProgressState,
  pub(crate) create_page_with_content: Rc<dyn Fn(String, String)>,
}

pub(crate) struct AppTransferHandlers {
  pub(crate) on_export_page_markdown: Rc<dyn Fn(Uuid)>,
  pub(crate) on_export_page_html: Rc<dyn Fn(Uuid)>,
  pub(crate) on_export_markdown: Rc<dyn Fn()>,
  pub(crate) on_export_html: Rc<dyn Fn()>,
  pub(crate) on_export_bundle: Rc<dyn Fn()>,
  pub(crate) export_workspace_zip: Rc<dyn Fn(Option<Uuid>, ArchiveExportFormat)>,
  pub(crate) export_folder_zip: Rc<dyn Fn(Uuid, ArchiveExportFormat)>,
  pub(crate) on_import_markdown: Rc<dyn Fn(String)>,
  pub(crate) on_import_zip_picker: Rc<dyn Fn(Option<Uuid>, bool)>,
  pub(crate) on_import_files_picker: Rc<dyn Fn(Option<Uuid>)>,
  pub(crate) on_import_folder_picker: Rc<dyn Fn(Option<Uuid>)>,
}

/// Build all native OS file-dialog export/import callbacks.
///
/// Every async dialog task is spawned under `app_owner` so closing a context
/// menu, workspace switcher, or app menu never cancels the native OS dialog.
pub(crate) fn build_transfer_handlers(ctx: AppTransferContext) -> AppTransferHandlers {
  let AppTransferContext {
    app_owner,
    vault,
    bridge,
    tree,
    docs_store,
    active_doc,
    active_origin,
    active_title,
    active_workspace_id,
    workspace_name,
    workspaces,
    export_preview,
    e2ee_state,
    cloud_session,
    import_progress,
    create_page_with_content,
  } = ctx;

  let spawn_save_dialog = move |suggested: String,
                                filter_name: &'static str,
                                exts: &'static [&'static str],
                                bytes: Vec<u8>,
                                label: &'static str,
                                br_c: Rc<MicaDocumentBridge>| {
    app_owner.run(move || {
      spawn(async move {
        match transfer::save_bytes_with_dialog(&suggested, filter_name, exts, &bytes).await {
          Ok(Some(path)) => {
            export_preview.set(tf!(
              "已导出 {label}：{}（{} 字节）",
              "Exported {label}: {} ({} bytes)",
              path.display(),
              bytes.len()
            ));
            br_c.set_status_flash(tf!("已导出 {label}", "Exported {label}"));
          }
          Ok(None) => {}
          Err(err) => {
            export_preview.set(tf!(
              "导出 {label} 失败：{err}",
              "Could not export {label}: {err}"
            ));
            br_c.set_status_flash(tf!("导出失败：{err}", "Export failed: {err}"));
          }
        }
      });
    });
  };

  let on_export_page_markdown: Rc<dyn Fn(Uuid)> = {
    let br = bridge.clone();
    let docs = docs_store.clone();
    let tree_ref = tree.clone();
    let v = vault.clone();
    let e2 = e2ee_state.clone();
    let cs = cloud_session.clone();
    Rc::new(move |doc_id: Uuid| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      if e2.is_workspace_locked(&orig, cur_ws) {
        export_preview.set(t!(LOCKED_E2EE_EXPORT_MSG).to_string());
        br.set_status_flash(t!(LOCKED_E2EE_EXPORT_MSG));
        return;
      }
      br.flush_pending_persist();
      let is_active = active_doc.get_untracked() == Some(doc_id);
      let is_e2ee = e2.is_workspace_encrypted(cur_ws);
      let md = if is_active {
        br.export_markdown()
      } else {
        docs
          .borrow()
          .get(&doc_id)
          .cloned()
          .or_else(|| {
            if is_e2ee {
              mica_client::E2eeVaultBridge::load_doc_decrypted(
                &v,
                &orig,
                cur_ws,
                doc_id,
                &e2.key_manager,
              )
              .ok()
              .flatten()
              .map(|doc| mica_client::doc_markdown::markdown_from_doc(&doc))
            } else {
              v.load_markdown(&orig, doc_id)
            }
          })
          .unwrap_or_default()
      };
      let title = if is_active {
        active_title.get_untracked()
      } else {
        tree_ref
          .borrow()
          .all_live_rows()
          .into_iter()
          .find(|r| !r.is_folder && (r.object_id == doc_id || r.view_id == doc_id))
          .map(|r| r.name)
          .unwrap_or_else(|| "untitled".to_string())
      };
      let suggested = format!("{}.md", transfer::sanitize_filename(&title, "untitled"));
      spawn_save_dialog(
        suggested,
        "Markdown",
        &["md"],
        cs.markdown_outside(Some(doc_id), &md).into_bytes(),
        "Markdown",
        br.clone(),
      );
    })
  };

  let on_export_page_html: Rc<dyn Fn(Uuid)> = {
    let br = bridge.clone();
    let docs = docs_store.clone();
    let tree_ref = tree.clone();
    let v = vault.clone();
    let e2 = e2ee_state.clone();
    let cs = cloud_session.clone();
    Rc::new(move |doc_id: Uuid| {
      let orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      if e2.is_workspace_locked(&orig, cur_ws) {
        export_preview.set(t!(LOCKED_E2EE_EXPORT_MSG).to_string());
        br.set_status_flash(t!(LOCKED_E2EE_EXPORT_MSG));
        return;
      }
      br.flush_pending_persist();
      let is_active = active_doc.get_untracked() == Some(doc_id);
      let is_e2ee = e2.is_workspace_encrypted(cur_ws);
      let title = if is_active {
        active_title.get_untracked()
      } else {
        tree_ref
          .borrow()
          .all_live_rows()
          .into_iter()
          .find(|r| !r.is_folder && (r.object_id == doc_id || r.view_id == doc_id))
          .map(|r| r.name)
          .unwrap_or_else(|| "untitled".to_string())
      };
      let html_body = if is_active {
        br.export_html()
      } else {
        let md = docs
          .borrow()
          .get(&doc_id)
          .cloned()
          .or_else(|| {
            if is_e2ee {
              mica_client::E2eeVaultBridge::load_doc_decrypted(
                &v,
                &orig,
                cur_ws,
                doc_id,
                &e2.key_manager,
              )
              .ok()
              .flatten()
              .map(|doc| mica_client::doc_markdown::markdown_from_doc(&doc))
            } else {
              v.load_markdown(&orig, doc_id)
            }
          })
          .unwrap_or_default();
        let blocks = mica_md::parse_body(
          &cs.markdown_outside(Some(doc_id), &md),
          mica_md::ParseMode::Document,
        );
        mica_md::render_html_body(&blocks, &mica_md::HtmlOptions::default())
      };
      let prof = crate::extension_themes::export_theme_profile();
      let print_theme = transfer::PrintHtmlTheme {
        bg_hex: prof.bg_hex,
        text_hex: prof.text_hex,
        muted_hex: prof.muted_hex,
        accent_hex: prof.accent_hex,
        border_hex: prof.border_hex,
        code_bg_hex: prof.code_bg_hex,
        quote_hex: prof.quote_hex,
        table_header_hex: prof.table_header_hex,
        body_font_css: prof.body_font_css,
        heading_font_css: prof.heading_font_css,
        code_font_css: prof.code_font_css,
      };
      let full_html = transfer::wrap_themed_print_html(&title, &html_body, &print_theme, false);
      let suggested = format!("{}.html", transfer::sanitize_filename(&title, "untitled"));
      spawn_save_dialog(
        suggested,
        "HTML Document",
        &["html"],
        full_html.into_bytes(),
        "HTML",
        br.clone(),
      );
    })
  };

  let on_export_markdown: Rc<dyn Fn()> = {
    let exp = on_export_page_markdown.clone();
    let br = bridge.clone();
    Rc::new(move || {
      if let Some(doc_id) = active_doc.get_untracked() {
        exp(doc_id);
      } else {
        let suggested = format!(
          "{}.md",
          transfer::sanitize_filename(&active_title.get_untracked(), "untitled")
        );
        spawn_save_dialog(
          suggested,
          "Markdown",
          &["md"],
          br.export_markdown().into_bytes(),
          "Markdown",
          br.clone(),
        );
      }
    })
  };

  let on_export_html: Rc<dyn Fn()> = {
    let exp = on_export_page_html.clone();
    let br = bridge.clone();
    Rc::new(move || {
      if let Some(doc_id) = active_doc.get_untracked() {
        exp(doc_id);
      } else {
        let title = active_title.get_untracked();
        let prof = crate::extension_themes::export_theme_profile();
        let print_theme = transfer::PrintHtmlTheme {
          bg_hex: prof.bg_hex,
          text_hex: prof.text_hex,
          muted_hex: prof.muted_hex,
          accent_hex: prof.accent_hex,
          border_hex: prof.border_hex,
          code_bg_hex: prof.code_bg_hex,
          quote_hex: prof.quote_hex,
          table_header_hex: prof.table_header_hex,
          body_font_css: prof.body_font_css,
          heading_font_css: prof.heading_font_css,
          code_font_css: prof.code_font_css,
        };
        let full = transfer::wrap_themed_print_html(&title, &br.export_html(), &print_theme, false);
        let suggested = format!("{}.html", transfer::sanitize_filename(&title, "untitled"));
        spawn_save_dialog(
          suggested,
          "HTML Document",
          &["html"],
          full.into_bytes(),
          "HTML",
          br.clone(),
        );
      }
    })
  };

  let on_export_bundle: Rc<dyn Fn()> = {
    let tree_ref = tree.clone();
    let docs = docs_store.clone();
    let v = vault.clone();
    let br = bridge.clone();
    let e2 = e2ee_state.clone();
    Rc::new(move || {
      let cur_orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      if e2.is_workspace_locked(&cur_orig, cur_ws) {
        export_preview.set(t!(LOCKED_E2EE_EXPORT_MSG).to_string());
        br.set_status_flash(t!(LOCKED_E2EE_EXPORT_MSG));
        return;
      }
      br.flush_pending_persist();
      if let Some(aid) = active_doc.get_untracked() {
        docs.borrow_mut().insert(aid, br.export_markdown());
      }
      let ws_name = workspace_name.get_untracked();
      let (live, _) = collect_all_views(&tree_ref.borrow());
      let mut docs_snap = docs.borrow().clone();
      let is_e2ee = e2.is_workspace_encrypted(cur_ws);
      if is_e2ee
        && let Ok((_, dec_docs)) = mica_client::E2eeVaultBridge::export_workspace_decrypted(
          &v,
          &cur_orig,
          cur_ws,
          &e2.key_manager,
        )
      {
        for (doc_id, md) in dec_docs {
          docs_snap.entry(doc_id).or_insert(md);
        }
      }
      let pages: Vec<(String, String)> = live
        .into_iter()
        .filter(cloud_sync::is_page_view)
        .map(|v| {
          (
            v.name,
            docs_snap.get(&v.object_id).cloned().unwrap_or_default(),
          )
        })
        .collect();
      match transfer::serialize_workspace_bundle(&ws_name, &pages) {
        Ok(json) => {
          let suggested = format!(
            "{}.mica.json",
            transfer::sanitize_filename(&ws_name, "mica-workspace")
          );
          let label = if is_e2ee {
            t!("加密工作区明文备份（请妥善保管）")
          } else {
            t!("工作区备份")
          };
          spawn_save_dialog(
            suggested,
            "Mica Backup JSON",
            &["json"],
            json.into_bytes(),
            label,
            br.clone(),
          );
        }
        Err(err) => {
          export_preview.set(tf!(
            "导出备份失败：{err}",
            "Could not export the backup: {err}"
          ));
          br.set_status_flash(tf!("导出失败：{err}", "Export failed: {err}"));
        }
      }
    })
  };

  let export_workspace_zip: Rc<dyn Fn(Option<Uuid>, ArchiveExportFormat)> = {
    let tree_ref = tree.clone();
    let docs = docs_store.clone();
    let v = vault.clone();
    let br = bridge.clone();
    let e2 = e2ee_state.clone();
    Rc::new(move |target_ws: Option<Uuid>, fmt: ArchiveExportFormat| {
      let cur_ws = active_workspace_id.get_untracked();
      let want_ws = target_ws.unwrap_or(cur_ws);
      let ws_info = workspaces
        .get_untracked()
        .into_iter()
        .find(|w| w.id == want_ws);
      let want_orig = if want_ws == cur_ws {
        active_origin.get_untracked()
      } else {
        ws_info
          .as_ref()
          .map(|w| w.origin.clone())
          .unwrap_or_else(|| DEFAULT_ORIGIN.to_string())
      };
      if e2.is_workspace_locked(&want_orig, want_ws) {
        export_preview.set(t!(LOCKED_E2EE_EXPORT_MSG).to_string());
        br.set_status_flash(t!(LOCKED_E2EE_EXPORT_MSG));
        return;
      }
      br.flush_pending_persist();
      if let Some(aid) = active_doc.get_untracked() {
        docs.borrow_mut().insert(aid, br.export_markdown());
      }
      let is_e2ee = e2.is_workspace_encrypted(want_ws);
      let (ws_name, live, docs_map) = if want_ws == cur_ws {
        let (live, _) = collect_all_views(&tree_ref.borrow());
        let mut map = docs.borrow().clone();
        if is_e2ee
          && let Ok((_, dec_docs)) = mica_client::E2eeVaultBridge::export_workspace_decrypted(
            &v,
            &want_orig,
            want_ws,
            &e2.key_manager,
          )
        {
          for (doc_id, md) in dec_docs {
            map.entry(doc_id).or_insert(md);
          }
        }
        (workspace_name.get_untracked(), live, map)
      } else if is_e2ee {
        let name = ws_info
          .map(|w| w.name)
          .unwrap_or_else(|| "encrypted-workspace".to_string());
        match mica_client::E2eeVaultBridge::export_workspace_decrypted(
          &v,
          &want_orig,
          want_ws,
          &e2.key_manager,
        ) {
          Ok((live, map)) => (name, live, map),
          Err(err) => {
            export_preview.set(tf!(
              "解密导出失败：{err}",
              "Could not decrypt for export: {err}"
            ));
            br.set_status_flash(tf!(
              "解密导出失败：{err}",
              "Could not decrypt for export: {err}"
            ));
            return;
          }
        }
      } else {
        let name = ws_info
          .map(|w| w.name)
          .unwrap_or_else(|| "workspace".to_string());
        let live: Vec<mica_api_types::View> = v
          .list_views(&want_orig)
          .into_iter()
          .filter(|row| !row.is_deleted && row.workspace_id == want_ws)
          .collect();
        let mut map = HashMap::new();
        for row in &live {
          if cloud_sync::is_page_view(row)
            && let Some(md) = v.load_markdown(&want_orig, row.object_id)
          {
            map.insert(row.object_id, md);
          }
        }
        (name, live, map)
      };
      match transfer::build_workspace_zip_bytes(&ws_name, &live, &docs_map, fmt) {
        Ok(bytes) => {
          let ext = if fmt == ArchiveExportFormat::BackupMicaZip {
            "mica.zip"
          } else {
            "zip"
          };
          let suggested = format!(
            "{}.{ext}",
            transfer::sanitize_filename(&ws_name, "workspace")
          );
          let label = if is_e2ee {
            t!("加密工作区明文 ZIP（请妥善保管）")
          } else {
            "ZIP"
          };
          spawn_save_dialog(suggested, "ZIP Archive", &["zip"], bytes, label, br.clone());
        }
        Err(e) => {
          export_preview.set(tf!("打包 ZIP 失败：{e}", "Could not create the ZIP: {e}"));
          br.set_status_flash(tf!("打包失败：{e}", "Could not create the archive: {e}"));
        }
      }
    })
  };

  let export_folder_zip: Rc<dyn Fn(Uuid, ArchiveExportFormat)> = {
    let tree_ref = tree.clone();
    let docs = docs_store.clone();
    let v = vault.clone();
    let br = bridge.clone();
    let e2 = e2ee_state.clone();
    Rc::new(move |root_id: Uuid, fmt: ArchiveExportFormat| {
      let cur_orig = active_origin.get_untracked();
      let cur_ws = active_workspace_id.get_untracked();
      if e2.is_workspace_locked(&cur_orig, cur_ws) {
        export_preview.set(t!(LOCKED_E2EE_EXPORT_MSG).to_string());
        br.set_status_flash(t!(LOCKED_E2EE_EXPORT_MSG));
        return;
      }
      br.flush_pending_persist();
      if let Some(aid) = active_doc.get_untracked() {
        docs.borrow_mut().insert(aid, br.export_markdown());
      }
      let (live, _) = collect_all_views(&tree_ref.borrow());
      let folder_name = live
        .iter()
        .find(|v| v.id == root_id || v.object_id == root_id)
        .map(|v| v.name.clone())
        .unwrap_or_else(|| "export".to_string());
      let mut docs_map = docs.borrow().clone();
      let is_e2ee = e2.is_workspace_encrypted(cur_ws);
      if is_e2ee
        && let Ok((_, dec_docs)) = mica_client::E2eeVaultBridge::export_workspace_decrypted(
          &v,
          &cur_orig,
          cur_ws,
          &e2.key_manager,
        )
      {
        for (doc_id, md) in dec_docs {
          docs_map.entry(doc_id).or_insert(md);
        }
      }
      let site = br.page_site().unwrap_or_default();
      match transfer::build_subtree_zip_bytes(root_id, &live, &docs_map, fmt, &site) {
        Ok(bytes) => {
          let ext = if fmt == ArchiveExportFormat::BackupMicaZip {
            "mica.zip"
          } else {
            "zip"
          };
          let suggested = format!(
            "{}.{ext}",
            transfer::sanitize_filename(&folder_name, "export")
          );
          let label = if is_e2ee {
            t!("加密目录明文 ZIP（请妥善保管）")
          } else {
            "ZIP"
          };
          spawn_save_dialog(suggested, "ZIP Archive", &["zip"], bytes, label, br.clone());
        }
        Err(e) => {
          export_preview.set(tf!("打包失败：{e}", "Could not create the archive: {e}"));
          br.set_status_flash(tf!("打包失败：{e}", "Could not create the archive: {e}"));
        }
      }
    })
  };

  let on_import_markdown: Rc<dyn Fn(String)> = {
    let create_page = create_page_with_content.clone();
    Rc::new(
      move |path: String| match transfer::import_markdown_from_path(&path) {
        Ok((title, md)) => {
          export_preview.set(tf!(
            "已导入页面「{}」（{} 字节）",
            "Imported page “{}” ({} bytes)",
            title,
            md.len()
          ));
          create_page(title, md);
        }
        Err(err) => export_preview.set(tf!("导入失败：{err}", "Import failed: {err}")),
      },
    )
  };

  // Non-blocking chunked batch importer (local SQLite vault & cloud API) wired
  // directly to the bottom-right `ImportProgressState` HUD.
  type BatchImportFn = Rc<dyn Fn(Option<Uuid>, Vec<ImportedPageSpec>, String, u64)>;
  let run_batch_import: BatchImportFn = {
    let cs = cloud_session.clone();
    let prog = import_progress.clone();
    let br = bridge.clone();
    Rc::new(
      move |base_parent: Option<Uuid>, specs: Vec<ImportedPageSpec>, label: String, gen_id: u64| {
        if specs.is_empty() {
          prog.finish(gen_id, label, 0, 0, false, Some(app_owner));
          return;
        }
        let orig = active_origin.get_untracked();
        let cur_ws = active_workspace_id.get_untracked();
        if cloud_sync::is_cloud_origin(&orig)
          && cs.is_cloud_signed_in.get_untracked()
          && !cur_ws.is_nil()
        {
          cs.import_cloud_pages(
            orig,
            cur_ws,
            base_parent,
            specs,
            Some((prog.clone(), gen_id, label)),
          );
          return;
        }
        let total = specs.len();
        prog.start_importing(gen_id, label.clone(), total);
        let cs_loc = cs.clone();
        let prog_loc = prog.clone();
        let br_loc = br.clone();
        app_owner.run(move || {
          spawn(async move {
            let mut folder_cache: HashMap<(Option<Uuid>, String), Uuid> = HashMap::new();
            let mut last_opened: Option<(Uuid, String)> = None;
            let mut imported = 0usize;
            let mut cancelled = false;
            const CHUNK_SIZE: usize = 4;

            for (idx, spec) in specs.into_iter().enumerate() {
              if prog_loc.is_cancelled(gen_id)
                || cs_loc.active_origin.get_untracked() != orig
                || cs_loc.active_workspace_id.get_untracked() != cur_ws
              {
                cancelled = true;
                break;
              }
              let spec_title = spec.title.clone();
              let mut parent = base_parent;
              for seg in spec.folder_path {
                let seg_trim = seg.trim().to_string();
                if seg_trim.is_empty() {
                  continue;
                }
                let key = (parent, seg_trim.clone());
                let fid = if let Some(&existing) = folder_cache.get(&key) {
                  existing
                } else {
                  let fid = Uuid::new_v4();
                  let pos = format!(
                    "{:010}",
                    (cs_loc.tree.borrow().all_live_rows().len() + 1) * 10
                  );
                  let f = crate::make_view(cur_ws, fid, &seg_trim, "folder", parent, &pos);
                  crate::e2ee_runtime::save_local_view_for_workspace(
                    &cs_loc.vault,
                    &cs_loc.e2ee_state,
                    &orig,
                    cur_ws,
                    &f,
                  );
                  {
                    let mut t = cs_loc.tree.borrow_mut();
                    t.upsert_view(f);
                    t.set_expanded(fid, true);
                  }
                  folder_cache.insert(key, fid);
                  fid
                };
                parent = Some(fid);
              }
              let doc_id = Uuid::new_v4();
              let pos = format!(
                "{:010}",
                (cs_loc.tree.borrow().all_live_rows().len() + 1) * 10
              );
              let mut page = crate::make_view(cur_ws, doc_id, &spec.title, "page", parent, &pos);
              page.id = spec.view_id;
              crate::e2ee_runtime::save_local_view_for_workspace(
                &cs_loc.vault,
                &cs_loc.e2ee_state,
                &orig,
                cur_ws,
                &page,
              );
              let local_md = if cs_loc.is_workspace_e2ee(cur_ws) && !spec.assets.is_empty() {
                let mut e2ee_map = HashMap::new();
                for asset in &spec.assets {
                  let fid = Uuid::new_v4();
                  if let Ok((mcef, meta)) = mica_client::E2eeKeyManager::encrypt_file_for_upload(
                    cur_ws,
                    fid,
                    &asset.bytes,
                    &asset.file_name,
                    &asset.mime_type,
                  ) {
                    crate::image_blocks::cas_put_blob_as(&fid.to_string(), &mcef);
                    e2ee_map.insert(asset.raw_ref.clone(), (fid, meta));
                  }
                }
                let doc = crate::transfer::build_e2ee_imported_doc(&spec.markdown, &e2ee_map);
                let _ = mica_client::E2eeVaultBridge::save_doc_ciphertext(
                  &cs_loc.vault,
                  &orig,
                  cur_ws,
                  doc_id,
                  &doc,
                  &cs_loc.e2ee_state.key_manager,
                );
                spec.markdown
              } else {
                let mut cas_repl = HashMap::new();
                for asset in &spec.assets {
                  if let Some(key) = crate::image_blocks::cas_put_blob(&asset.bytes)
                    && let Some(uri) = crate::image_blocks::cas_blob_file_uri(&key)
                  {
                    cas_repl.insert(asset.raw_ref.clone(), uri);
                  }
                }
                let rewritten =
                  crate::transfer::rewrite_markdown_image_refs(&spec.markdown, &cas_repl);
                crate::e2ee_runtime::save_local_doc_for_workspace(
                  &cs_loc.vault,
                  &cs_loc.e2ee_state,
                  &orig,
                  cur_ws,
                  doc_id,
                  &rewritten,
                  false,
                );
                rewritten
              };
              if !cs_loc.is_workspace_e2ee(cur_ws) {
                cs_loc.vault.record_doc_created(
                  &orig,
                  cur_ws,
                  doc_id,
                  mica_core::ActivitySource::Import,
                  &local_md,
                );
              }
              {
                let mut t = cs_loc.tree.borrow_mut();
                t.upsert_view(page);
                if let Some(pid) = parent {
                  t.set_expanded(pid, true);
                }
              }
              cs_loc.docs_store.borrow_mut().insert(doc_id, local_md);
              last_opened = Some((doc_id, spec_title.clone()));
              imported += 1;

              prog_loc.advance(gen_id, &label, idx + 1, total, &spec_title, 0);
              if (idx + 1).is_multiple_of(CHUNK_SIZE) {
                (cs_loc.sync_tree_snapshots)();
                timer(std::time::Duration::from_millis(0)).await;
              }
            }

            (cs_loc.sync_tree_snapshots)();
            if let Some((did, title)) = last_opened {
              (cs_loc.open_doc_internal)(did, title, true, false);
            }
            let msg = if cancelled {
              tf!(
                "已取消导入，已完成 {imported} 篇页面",
                "Import cancelled. {imported} pages were imported"
              )
            } else {
              tf!("已导入 {imported} 篇页面", "Imported {imported} pages")
            };
            export_preview.set(msg.clone());
            br_loc.set_status_flash(msg);
            prog_loc.finish(gen_id, label, imported, 0, cancelled, Some(app_owner));
          });
        });
      },
    )
  };

  let on_import_zip_picker: Rc<dyn Fn(Option<Uuid>, bool)> = {
    let imp = run_batch_import.clone();
    let prog = import_progress.clone();
    let br = bridge.clone();
    Rc::new(move |parent: Option<Uuid>, notion: bool| {
      let imp_c = imp.clone();
      let prog_c = prog.clone();
      let br_c = br.clone();
      app_owner.run(move || {
        spawn(async move {
          match transfer::pick_import_file_bytes("ZIP Archive", &["zip"], false).await {
            Ok(mut files) if !files.is_empty() => {
              let file = files.remove(0);
              let label = file.name.clone();
              let gen_id = prog_c.start_scanning(label.clone());
              let bytes = file.bytes;
              let parsed = mica_client::net::run_blocking(move || {
                transfer::parse_zip_archive_to_pages(&bytes, notion)
              })
              .await;
              if prog_c.is_cancelled(gen_id) {
                prog_c.finish(gen_id, label, 0, 0, true, Some(app_owner));
                return;
              }
              match parsed {
                Ok(specs) => imp_c(parent, specs, label, gen_id),
                Err(e) => {
                  export_preview.set(tf!("解析 ZIP 失败：{e}", "Could not read the ZIP: {e}"));
                  br_c.set_status_flash(tf!("导入失败：{e}", "Import failed: {e}"));
                  prog_c.fail(gen_id, label, e);
                }
              }
            }
            Ok(_) => {}
            Err(e) => {
              export_preview.set(tf!("选择文件失败：{e}", "Could not choose a file: {e}"));
              br_c.set_status_flash(tf!("选择文件失败：{e}", "Could not choose a file: {e}"));
            }
          }
        });
      });
    })
  };

  let on_import_files_picker: Rc<dyn Fn(Option<Uuid>)> = {
    let imp = run_batch_import.clone();
    let prog = import_progress.clone();
    let br = bridge.clone();
    Rc::new(move |parent: Option<Uuid>| {
      let imp_c = imp.clone();
      let prog_c = prog.clone();
      let br_c = br.clone();
      app_owner.run(move || {
        spawn(async move {
          match transfer::pick_import_file_bytes(
            "Markdown / ZIP / SVG",
            &["md", "markdown", "txt", "zip", "svg"],
            true,
          )
          .await
          {
            Ok(files) if !files.is_empty() => {
              let label = if files.len() == 1 {
                files[0].name.clone()
              } else {
                tf!("{} 个文件", "{} files", files.len())
              };
              let gen_id = prog_c.start_scanning(label.clone());
              let all_specs = mica_client::net::run_blocking(move || {
                let mut out = Vec::new();
                for f in files {
                  if let Ok(specs) = transfer::parse_picked_file_bytes(&f.name, &f.bytes, false) {
                    out.extend(specs);
                  }
                }
                out
              })
              .await;
              if prog_c.is_cancelled(gen_id) {
                prog_c.finish(gen_id, label, 0, 0, true, Some(app_owner));
                return;
              }
              imp_c(parent, all_specs, label, gen_id);
            }
            Ok(_) => {}
            Err(e) => {
              export_preview.set(tf!("选择文件失败：{e}", "Could not choose a file: {e}"));
              br_c.set_status_flash(tf!("选择文件失败：{e}", "Could not choose a file: {e}"));
            }
          }
        });
      });
    })
  };

  let on_import_folder_picker: Rc<dyn Fn(Option<Uuid>)> = {
    let imp = run_batch_import;
    let prog = import_progress;
    let br = bridge.clone();
    Rc::new(move |parent: Option<Uuid>| {
      let imp_c = imp.clone();
      let prog_c = prog.clone();
      let br_c = br.clone();
      app_owner.run(move || {
        spawn(async move {
          match transfer::pick_import_folder().await {
            Ok(Some(dir)) => {
              let label = dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(t!("导入文件夹"))
                .to_string();
              let gen_id = prog_c.start_scanning(label.clone());
              // Offload disk walking & Markdown parsing off the UI thread so the
              // window remains 100% responsive and immediately paints the progress HUD.
              let dir_bg = dir.clone();
              let scanned = mica_client::net::run_blocking(move || {
                transfer::import_folder_from_disk(&dir_bg, true)
              })
              .await;
              if prog_c.is_cancelled(gen_id) {
                prog_c.finish(gen_id, label, 0, 0, true, Some(app_owner));
                return;
              }
              match scanned {
                Ok(specs) => imp_c(parent, specs, label, gen_id),
                Err(e) => {
                  export_preview.set(tf!(
                    "导入文件夹失败：{e}",
                    "Could not import the folder: {e}"
                  ));
                  br_c.set_status_flash(tf!("导入失败：{e}", "Import failed: {e}"));
                  prog_c.fail(gen_id, label, e);
                }
              }
            }
            Ok(None) => {}
            Err(e) => {
              export_preview.set(tf!("选择文件夹失败：{e}", "Could not choose a folder: {e}"));
              br_c.set_status_flash(tf!("选择文件夹失败：{e}", "Could not choose a folder: {e}"));
            }
          }
        });
      });
    })
  };

  AppTransferHandlers {
    on_export_page_markdown,
    on_export_page_html,
    on_export_markdown,
    on_export_html,
    on_export_bundle,
    export_workspace_zip,
    export_folder_zip,
    on_import_markdown,
    on_import_zip_picker,
    on_import_files_picker,
    on_import_folder_picker,
  }
}

pub(crate) struct CrossWorkspaceTransferCtx {
  pub(crate) app_owner: Owner,
  pub(crate) vault: Rc<VaultStore>,
  pub(crate) bridge: Rc<MicaDocumentBridge>,
  pub(crate) docs_store: Rc<RefCell<HashMap<Uuid, String>>>,
  pub(crate) cloud_connector: Rc<RefCell<CloudConnector>>,
  pub(crate) cloud_session: cloud_sync::CloudSessionHandles,
  pub(crate) is_cloud_signed_in: Signal<bool>,
  pub(crate) server_url: Signal<String>,
  pub(crate) reload_tree: Rc<dyn Fn()>,
  pub(crate) active_workspace_id: Signal<Uuid>,
  pub(crate) active_origin: Signal<String>,
  pub(crate) workspaces: Signal<Vec<WorkspaceEntry>>,
  pub(crate) transfer_source_ids: Signal<Vec<Uuid>>,
  pub(crate) transfer_copy_mode: Signal<bool>,
  pub(crate) transfer_modal_open: Signal<bool>,
}

/// Build the `TransferDialogState` for the 440px cross-workspace copy/move modal.
///
/// - **Cloud workspaces**: calls the authoritative server endpoints
///   (`GET /api/workspaces/{dest}/views` for the live folder picker and
///   `POST /api/workspaces/{src}/views/batch-transfer` for both `dry_run` preview
///   and atomic commit so blobs are physically copied into the destination
///   workspace and `file_id`s are rewritten before the source is soft-deleted).
/// - **Local workspaces**: filters views strictly by workspace ID, flushes pending
///   editor changes first, counts real local subtree stats, and clones Markdown
///   preserving on-device CAS image URIs.
pub(crate) fn build_transfer_dialog_state(ctx: CrossWorkspaceTransferCtx) -> TransferDialogState {
  let CrossWorkspaceTransferCtx {
    app_owner,
    vault,
    bridge,
    docs_store,
    cloud_connector,
    cloud_session,
    is_cloud_signed_in,
    server_url,
    reload_tree,
    active_workspace_id,
    active_origin,
    workspaces,
    transfer_source_ids,
    transfer_copy_mode,
    transfer_modal_open,
  } = ctx;

  let cur_ws = active_workspace_id.get_untracked();
  let cur_orig = active_origin.get_untracked();
  let dests: Vec<TransferDestination> = workspaces
    .get_untracked()
    .into_iter()
    .filter(|w| w.id != cur_ws && w.origin == cur_orig)
    .map(|w| TransferDestination {
      id: w.id,
      name: w.name,
    })
    .collect();
  let src_ids = transfer_source_ids.get_untracked();
  let copy_mode = transfer_copy_mode.get_untracked();

  let load_gen = signal(0u64);
  let preview_gen = signal(0u64);
  let confirm_gen = signal(0u64);

  let vt_load = vault.clone();
  let cc_load = cloud_connector.clone();
  let on_load_tree: TransferLoadTreeFn = Rc::new(
    move |dest_ws: Uuid, dest_tree: Signal<Vec<TransferDestinationNode>>| {
      let epoch = load_gen.get_untracked().wrapping_add(1);
      load_gen.set(epoch);
      let orig = workspaces
        .get_untracked()
        .into_iter()
        .find(|w| w.id == dest_ws)
        .map(|w| w.origin)
        .unwrap_or_else(|| DEFAULT_ORIGIN.to_string());

      // Seed immediately from cached/local views scoped strictly to `dest_ws`.
      let cached: Vec<TransferDestinationNode> = vt_load
        .list_workspace_views(&orig, dest_ws)
        .into_iter()
        .filter(|v| !v.is_deleted)
        .map(|v| TransferDestinationNode::from(&v))
        .collect();
      dest_tree.set(cached);

      if cloud_sync::is_cloud_origin(&orig) && is_cloud_signed_in.get_untracked() {
        let cc = cc_load.clone();
        let expected_orig = orig.clone();
        app_owner.run(move || {
          spawn(async move {
            let mut conn = cc.borrow().clone();
            let res =
              cloud_sync::with_auto_refresh(
                &mut conn,
                |c| async move { c.list_views(dest_ws).await },
              )
              .await;
            if load_gen.get_untracked() != epoch
              || active_origin.get_untracked() != expected_orig
              || !transfer_modal_open.get_untracked()
            {
              return;
            }
            if let Ok((views, _)) = res {
              let nodes: Vec<TransferDestinationNode> = views
                .into_iter()
                .filter(|v| !v.is_deleted && v.workspace_id == dest_ws)
                .map(|v| TransferDestinationNode::from(&v))
                .collect();
              dest_tree.set(nodes);
            }
          });
        });
      }
    },
  );

  let vt_prev = vault.clone();
  let cc_prev = cloud_connector.clone();
  let on_preview: TransferPreviewFn = Rc::new(
    move |dest_ws: Uuid,
          pick: DestinationPick,
          preview_sig: Signal<Option<TransferPreviewReport>>,
          error_sig: Signal<Option<String>>| {
      let epoch = preview_gen.get_untracked().wrapping_add(1);
      preview_gen.set(epoch);
      let src_orig = active_origin.get_untracked();
      let src_ws = active_workspace_id.get_untracked();
      let view_ids = transfer_source_ids.get_untracked();

      if cloud_sync::is_cloud_origin(&src_orig) {
        if !is_cloud_signed_in.get_untracked() {
          preview_sig.set(None);
          error_sig.set(Some(
            t!("云端登录已过期，请重新登录后再转移页面。").to_string(),
          ));
          return;
        }
        let req = TransferViewsRequest {
          dest_workspace_id: dest_ws,
          parent_view_id: pick.parent_view_id,
          before_view_id: pick.before_view_id,
          after_view_id: pick.after_view_id,
          remove_source: !copy_mode,
          dry_run: true,
          view_ids,
        };
        let cc = cc_prev.clone();
        app_owner.run(move || {
          spawn(async move {
            let mut conn = cc.borrow().clone();
            let res = cloud_sync::with_auto_refresh(&mut conn, |c| {
              let req = req.clone();
              async move { c.batch_transfer_views(src_ws, &req).await }
            })
            .await;
            if preview_gen.get_untracked() != epoch
              || active_origin.get_untracked() != src_orig
              || active_workspace_id.get_untracked() != src_ws
              || !transfer_modal_open.get_untracked()
            {
              return;
            }
            match res {
              Ok((rep, _)) => {
                preview_sig.set(Some(TransferPreviewReport {
                  documents: rep.documents,
                  folders: rep.folders,
                  images: rep.images,
                  dangling_links: rep.dangling_links,
                }));
                error_sig.set(None);
              }
              Err(err) => {
                preview_sig.set(None);
                error_sig.set(Some(tf!("预览失败：{err}", "Preview failed: {err}")));
              }
            }
          });
        });
        return;
      }

      // Local offline workspace dry-run count.
      let src_views = vt_prev.list_workspace_views(&src_orig, src_ws);
      let rep = compute_local_transfer_preview(&vt_prev, &src_orig, &src_views, &view_ids);
      preview_sig.set(Some(rep));
      error_sig.set(None);
    },
  );

  let vt_conf = vault;
  let br_conf = bridge;
  let docs_conf = docs_store;
  let cc_conf = cloud_connector;
  let cs_conf = cloud_session;
  let on_confirm: TransferConfirmFn = Rc::new(
    move |dest_ws: Uuid,
          pick: DestinationPick,
          busy_sig: Signal<bool>,
          error_sig: Signal<Option<String>>| {
      br_conf.flush_pending_persist();
      let src_orig = active_origin.get_untracked();
      let src_ws = active_workspace_id.get_untracked();
      let view_ids = transfer_source_ids.get_untracked();

      if cloud_sync::is_cloud_origin(&src_orig) {
        if !is_cloud_signed_in.get_untracked() {
          error_sig.set(Some(
            t!("云端登录已过期，请重新登录后再转移页面。").to_string(),
          ));
          return;
        }
        let epoch = confirm_gen.get_untracked().wrapping_add(1);
        confirm_gen.set(epoch);
        busy_sig.set(true);
        error_sig.set(None);

        let req = TransferViewsRequest {
          dest_workspace_id: dest_ws,
          parent_view_id: pick.parent_view_id,
          before_view_id: pick.before_view_id,
          after_view_id: pick.after_view_id,
          remove_source: !copy_mode,
          dry_run: false,
          view_ids: view_ids.clone(),
        };
        let cc = cc_conf.clone();
        let docs = docs_conf.clone();
        let cs = cs_conf.clone();
        let br = br_conf.clone();
        let srv_req = server_url.get_untracked();
        app_owner.run(move || {
          spawn(async move {
            let mut conn = cc.borrow().clone();
            let res = cloud_sync::with_auto_refresh(&mut conn, |c| {
              let req = req.clone();
              async move { c.batch_transfer_views(src_ws, &req).await }
            })
            .await;
            if confirm_gen.get_untracked() != epoch
              || active_origin.get_untracked() != src_orig
              || active_workspace_id.get_untracked() != src_ws
            {
              busy_sig.set(false);
              return;
            }
            busy_sig.set(false);
            match res {
              Ok((rep, _)) => {
                if !copy_mode {
                  let mut ds = docs.borrow_mut();
                  for sid in &view_ids {
                    ds.remove(sid);
                  }
                }
                transfer_modal_open.set(false);
                cs.refresh_views_only(srv_req, src_orig, src_ws);
                let verb = if copy_mode {
                  t!("已复制")
                } else {
                  t!("已移动")
                };
                let img_note = if rep.images > 0 {
                  tf!("（含 {} 张图片）", " (with {} images)", rep.images)
                } else {
                  String::new()
                };
                br.set_status_flash(tf!(
                  "{verb}到目标工作区{img_note}",
                  "{verb} to the target workspace{img_note}"
                ));
              }
              Err(err) => {
                error_sig.set(Some(tf!("转移失败：{err}", "Transfer failed: {err}")));
              }
            }
          });
        });
        return;
      }

      // Local offline workspace transfer (atomic local SQLite copy + optional trash).
      let Some(dest_orig) = workspaces
        .get_untracked()
        .into_iter()
        .find(|w| w.id == dest_ws)
        .map(|w| w.origin)
      else {
        error_sig.set(Some(t!("转移失败：未找到目标工作区").to_string()));
        return;
      };
      let src_views = vt_conf.list_workspace_views(&src_orig, src_ws);
      for sid in view_ids {
        if let Some(vrow) = src_views
          .iter()
          .find(|r| !r.is_deleted && (r.id == sid || r.object_id == sid))
        {
          clone_subtree_to_dest(
            &vt_conf,
            &src_orig,
            &dest_orig,
            dest_ws,
            &src_views,
            vrow,
            pick.parent_view_id,
          );
          if !copy_mode {
            let _ = vt_conf.trash_view_subtree(&src_orig, vrow.id);
          }
        }
      }
      reload_tree();
      transfer_modal_open.set(false);
    },
  );

  TransferDialogState {
    copy: copy_mode,
    item_count: src_ids.len().max(1),
    destinations: dests,
    on_load_tree,
    on_preview,
    on_confirm,
    on_close: Rc::new(move || transfer_modal_open.set(false)),
  }
}

fn compute_local_transfer_preview(
  vt: &VaultStore,
  src_orig: &str,
  src_views: &[mica_api_types::View],
  root_ids: &[Uuid],
) -> TransferPreviewReport {
  let mut visited = HashSet::new();
  let mut report = TransferPreviewReport::default();
  let mut stack: Vec<&mica_api_types::View> = root_ids
    .iter()
    .filter_map(|sid| {
      src_views
        .iter()
        .find(|r| !r.is_deleted && (r.id == *sid || r.object_id == *sid))
    })
    .collect();
  while let Some(vrow) = stack.pop() {
    if !visited.insert(vrow.id) {
      continue;
    }
    if cloud_sync::is_page_view(vrow) {
      report.documents += 1;
      if let Some(md) = vt.load_markdown(src_orig, vrow.object_id) {
        report.images += md.matches("![").count();
      }
    } else {
      report.folders += 1;
      for child in src_views
        .iter()
        .filter(|c| !c.is_deleted && c.parent_view_id == Some(vrow.id))
      {
        stack.push(child);
      }
    }
  }
  report
}

fn clone_subtree_to_dest(
  vt: &VaultStore,
  src_orig: &str,
  dest_orig: &str,
  dest_ws: Uuid,
  src_views: &[mica_api_types::View],
  vrow: &mica_api_types::View,
  parent_id: Option<Uuid>,
) {
  let mut cloned = vrow.clone();
  cloned.id = Uuid::new_v4();
  cloned.workspace_id = dest_ws;
  cloned.parent_view_id = parent_id;
  if cloud_sync::is_page_view(&cloned) {
    let new_obj = Uuid::new_v4();
    let md = vt
      .load_markdown(src_orig, vrow.object_id)
      .unwrap_or_default();
    cloned.object_id = new_obj;
    let _ = vt.save_markdown(dest_orig, new_obj, &md);
    vt.record_doc_created(
      dest_orig,
      dest_ws,
      new_obj,
      mica_core::ActivitySource::Transfer,
      &md,
    );
    let _ = vt.save_view(dest_orig, &cloned);
  } else {
    cloned.object_id = cloned.id;
    let _ = vt.save_view(dest_orig, &cloned);
    for child in src_views
      .iter()
      .filter(|c| !c.is_deleted && c.parent_view_id == Some(vrow.id))
    {
      clone_subtree_to_dest(
        vt,
        src_orig,
        dest_orig,
        dest_ws,
        src_views,
        child,
        Some(cloned.id),
      );
    }
  }
}
