//! Single-page export from the live editor and its current workspace.

use crate::i18n::{t, tf};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use mica_client::{download_url_bytes, net::CloudConnector, parse_mica_blob_link};
use mica_docx::{GraphicKind, WordGraphic};
use mica_md::page_link::{page_href, page_id};
use nsh_core::prelude::*;
use url::Url;
use uuid::Uuid;

use crate::{
  clipboard_platform::{decode_data_uri, mime_for_image},
  cloud_sync::{is_cloud_origin, refresh_session_single_flight},
  editor_bridge::MicaDocumentBridge,
  image_blocks::cas_read_blob,
  transfer::{sanitize_filename, save_bytes_with_dialog},
  word_graphics::{render_word_graphic, word_image_from_bytes},
};

pub(crate) fn action(
  owner: Owner,
  bridge: Rc<MicaDocumentBridge>,
  shared: Rc<RefCell<CloudConnector>>,
  active_origin: Signal<String>,
  workspace_id: Signal<Uuid>,
  active_doc: Signal<Option<Uuid>>,
  active_title: Signal<String>,
) -> Rc<dyn Fn()> {
  Rc::new(move || {
    let document = active_doc.get_untracked();
    if document.is_none() {
      return;
    }
    // Capture edits and their title together before the first await, including
    // edits that have not reached the outbox or server yet.
    let title = active_title.get_untracked();
    let site = bridge.page_site();
    let blocks = bridge.with_blocks(|blocks| {
      blocks
        .iter()
        .map(|block| {
          let mut block = block.to_md_block();
          if let Some(site) = &site {
            mica_md::page_link::rewrite_hrefs(&mut block.data, |href| {
              page_id(href).map(|id| format!("{site}{}", page_href(id)))
            });
          }
          block
        })
        .collect::<Vec<_>>()
    });
    let workspace = workspace_id.get_untracked();
    let origin = active_origin.get_untracked();
    let mut conn = shared.borrow().clone();
    let claim = conn.claims().capture();
    let shared = shared.clone();
    let current = move || {
      active_doc.get_untracked() == document
        && workspace_id.get_untracked() == workspace
        && active_origin.get_untracked() == origin
        && shared.borrow().claims().is_current(&claim)
    };
    let cloud = is_cloud_origin(&active_origin.get_untracked());
    let br = bridge.clone();
    br.set_status_flash(t!("正在导出 Word…"));
    owner.run(move || {
      spawn(async move {
        let result = async {
          let mut graphics = HashMap::new();
          for key in mica_docx::graphic_keys(&blocks) {
            if !current() {
              return Ok(None);
            }
            let graphic = if key.kind == GraphicKind::Image {
              load_image(&key.source, workspace, cloud, &mut conn, &current).await
            } else {
              render_word_graphic(&key).await
            }?;
            graphics.insert(key, graphic);
          }
          if !current() {
            return Ok(None);
          }
          let docx_style = crate::extension_themes::export_theme_profile().docx_style;
          let title_bg = title.clone();
          let bytes = mica_client::net::run_blocking(move || {
            mica_docx::write_docx_with_style(&title_bg, &blocks, &graphics, &docx_style)
              .map_err(|e| e.to_string())
          })
          .await?;
          if !current() {
            return Ok(None);
          }
          let name = format!("{}.docx", sanitize_filename(&title, t!("未命名")));
          save_bytes_with_dialog(&name, t!("Word 文档"), &["docx"], &bytes).await
        }
        .await;
        if current() {
          match result {
            Ok(Some(_)) => br.set_status_flash(t!("已导出 Word")),
            Ok(None) => {}
            Err(err) => {
              br.set_status_flash(tf!("导出 Word 失败：{err}", "Could not export Word: {err}"))
            }
          }
        }
      });
    });
  })
}

#[derive(Debug, PartialEq)]
enum ImageSource<'a> {
  Data(&'a str),
  LocalHash(&'a str),
  Attachment(Uuid),
  Http(Url),
}

fn image_source<'a>(
  source: &'a str,
  base: Option<&str>,
  workspace: Uuid,
) -> Result<ImageSource<'a>, String> {
  let source = source.trim();
  if source.starts_with("data:image/") {
    return Ok(ImageSource::Data(source));
  }
  if let Ok(id) = Uuid::parse_str(source) {
    return Ok(ImageSource::Attachment(id));
  }
  if source.len() == 64 && source.bytes().all(|c| c.is_ascii_hexdigit()) {
    return Ok(ImageSource::LocalHash(source));
  }
  if source.is_empty() || source.contains('\\') {
    return Err(t!("图片地址为空或不是可导出的 URL").into());
  }
  let url = Url::parse(source)
    .or_else(|_| Url::parse(base.ok_or(url::ParseError::RelativeUrlWithoutBase)?)?.join(source))
    .map_err(|_| t!("无法定位相对图片，请先将图片导入当前页面"))?;
  if !matches!(url.scheme(), "http" | "https")
    || !url.username().is_empty()
    || url.password().is_some()
  {
    return Err(t!("仅可导出附在页面上的本地图片或 HTTP(S) 图片").into());
  }
  if let Some(base) = base
    && let Ok(server) = Url::parse(base)
    && server.origin() == url.origin()
    && url.path().starts_with("/api/")
  {
    let (owner, id, _) = parse_mica_blob_link(url.as_str(), base.trim_end_matches('/'))
      .ok_or(t!("此 API 地址不是可导出的附件"))?;
    if owner != workspace {
      return Err(t!("图片属于其他工作区").into());
    }
    return Ok(ImageSource::Attachment(
      Uuid::parse_str(&id).map_err(|_| t!("无效的附件 ID"))?,
    ));
  }
  Ok(ImageSource::Http(url))
}

async fn load_image(
  source: &str,
  workspace: Uuid,
  cloud: bool,
  conn: &mut CloudConnector,
  current: &impl Fn() -> bool,
) -> Result<WordGraphic, String> {
  let base = cloud.then(|| conn.base_url());
  let (bytes, mime) = match image_source(source, base, workspace)? {
    ImageSource::Data(uri) => {
      let (mime, bytes) = decode_data_uri(uri).ok_or(t!("嵌入图片的数据无效"))?;
      (bytes, mime)
    }
    ImageSource::LocalHash(key) => {
      let key_owned = key.to_owned();
      let bytes = mica_client::net::run_blocking(move || cas_read_blob(&key_owned))
        .await
        .ok_or(t!("未找到已导入的本地图片"))?;
      (bytes, String::new())
    }
    ImageSource::Http(url) => download_url_bytes(url.as_str(), 25)
      .await
      .map_err(|_| t!("无法下载图片，请检查链接、网络或跨域权限"))?,
    ImageSource::Attachment(id) => {
      if !cloud || workspace.is_nil() {
        return Err(t!("当前页面未连接该附件所属的工作区").into());
      }
      let ids = [id.to_string()];
      let mut urls = conn.resolve_files(workspace, &ids).await;
      if current()
        && urls
          .as_ref()
          .err()
          .is_some_and(|e| CloudConnector::is_unauthorized_error(e))
      {
        refresh_session_single_flight(conn).await?;
        if !current() {
          return Err(t!("导出已取消").into());
        }
        urls = conn.resolve_files(workspace, &ids).await;
      }
      if !current() {
        return Err(t!("导出已取消").into());
      }
      let url = urls?
        .remove(&ids[0])
        .ok_or(t!("当前工作区中未找到图片附件"))?;
      download_url_bytes(&url, 25)
        .await
        .map_err(|_| t!("无法下载工作区图片附件"))?
    }
  };
  let mime = mime.split(';').next().unwrap_or_default().trim();
  let mime = if mime.starts_with("image/") {
    mime
  } else {
    mime_for_image(&bytes, source)
  };
  word_image_from_bytes(&bytes, mime).await
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn image_references_resolve_within_the_active_export_world() {
    let ws = Uuid::new_v4();
    let id = Uuid::new_v4();
    let base = Some("https://mica.example");
    let path = format!("/api/workspaces/{ws}/files/{id}/blob/a.png");
    assert_eq!(
      image_source(&path, base, ws),
      Ok(ImageSource::Attachment(id))
    );
    assert!(image_source(&path, base, Uuid::new_v4()).is_err());
    assert!(image_source("/api/auth/me", base, ws).is_err());
    assert!(image_source("file:///tmp/private.png", base, ws).is_err());
    assert!(image_source("C:\\private.png", base, ws).is_err());
    assert!(image_source("https://user:pw@elsewhere.test/a.png", base, ws).is_err());
    assert!(image_source("assets/a.png", None, ws).is_err());
    assert_eq!(
      image_source("assets/a.png", base, ws),
      Ok(ImageSource::Http(
        Url::parse("https://mica.example/assets/a.png").unwrap()
      ))
    );
  }

  #[test]
  fn embedded_image_uses_its_own_bytes_without_an_account() {
    let uri = "data:image/png;base64,iVBORw0KGgo=";
    assert_eq!(
      image_source(uri, None, Uuid::nil()),
      Ok(ImageSource::Data(uri))
    );
    let (mime, bytes) = decode_data_uri(uri).unwrap();
    assert_eq!(mime, "image/png");
    assert_eq!(bytes, b"\x89PNG\r\n\x1a\n");
  }
}
