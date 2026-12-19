//! Wire-level tests for the MCP v2 performance and capability upgrades:
//! - Cross-workspace `mica_search` (workspace_id omitted -> `GET /api/search`)
//! - `mica_resolve_path` (`GET /api/paths/resolve`)
//! - 1-RTT server-side batch outline (`mica_read_documents(mode="outline")`) + legacy fallback
//! - Path-based `mica_create_document` (`path`, `create_parents`, `on_conflict`) + cache warm
//! - Bulk `mica_create_documents`
//! - `mica_set_properties` + `dry_run` cache preservation
//! - Local image upload (`mica_add_image(file_path=...)`) for both presign->PUT->complete and dedup
//! - Compact JSON output (no pretty-print newlines/indentation)
//! - Idempotent GET transport retry on stale keep-alive connection drop

use std::sync::{Arc, Mutex};

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use crate::MicaMcp;
use crate::args::*;

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

enum Reply {
  Json(u16, Value),
  Drop,
}

async fn mock_api(replies: Vec<Reply>) -> (String, Seen) {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());
  let seen: Seen = Arc::new(Mutex::new(Vec::new()));
  let log = seen.clone();
  tokio::spawn(async move {
    for reply in replies {
      let Ok((socket, _)) = listener.accept().await else {
        return;
      };
      let mut reader = BufReader::new(socket);
      let mut req_line = String::new();
      if reader.read_line(&mut req_line).await.unwrap_or(0) == 0 {
        continue;
      }
      let mut len = 0usize;
      loop {
        let mut h = String::new();
        if reader.read_line(&mut h).await.unwrap_or(0) == 0 || h == "\r\n" {
          break;
        }
        if let Some((k, v)) = h.split_once(':')
          && k.eq_ignore_ascii_case("content-length")
        {
          len = v.trim().parse().unwrap_or(0);
        }
      }
      let mut body = vec![0u8; len];
      if len > 0 {
        let _ = reader.read_exact(&mut body).await;
      }
      let parsed = serde_json::from_slice(&body).unwrap_or(Value::Null);
      log
        .lock()
        .unwrap()
        .push((req_line.trim_end().to_string(), parsed));
      match reply {
        Reply::Json(status, val) => {
          let s = val.to_string();
          let resp = format!(
            "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{s}",
            s.len()
          );
          let _ = reader.get_mut().write_all(resp.as_bytes()).await;
          let _ = reader.get_mut().flush().await;
        }
        Reply::Drop => {
          // Close immediately without headers (simulates stale keep-alive EOF).
        }
      }
    }
  });
  (base, seen)
}

fn result_text(result: &CallToolResult) -> String {
  result
    .content
    .iter()
    .find_map(|c| c.as_text())
    .expect("text content")
    .text
    .clone()
}

fn result_json(result: &CallToolResult) -> Value {
  serde_json::from_str(&result_text(result)).expect("valid JSON")
}

#[tokio::test]
async fn cross_workspace_search_hits_global_search_and_applies_limit_and_compact_json() {
  let pref = Uuid::from_u128(42);
  let (base, seen) = mock_api(vec![Reply::Json(
    200,
    json!({
      "results": [
        {"view_id": Uuid::from_u128(1), "name": "Hit 1"},
        {"view_id": Uuid::from_u128(2), "name": "Hit 2"},
        {"view_id": Uuid::from_u128(3), "name": "Hit 3"}
      ]
    }),
  )])
  .await;
  let server = MicaMcp::new(base, "pat".into(), false);
  let res = server
    .mica_search(Parameters(SearchArgs {
      workspace_id: None,
      query: "rdma".into(),
      prefer_workspace_id: Some(pref),
      limit: Some(2),
    }))
    .await
    .unwrap();
  assert_ne!(res.is_error, Some(true));
  let raw = result_text(&res);
  assert!(!raw.contains('\n'), "output must be compact JSON: {raw}");
  let val: Value = serde_json::from_str(&raw).unwrap();
  assert_eq!(val["results"].as_array().unwrap().len(), 2);

  let reqs = seen.lock().unwrap();
  assert_eq!(reqs.len(), 1);
  assert!(reqs[0].0.starts_with("GET /api/search?"), "{}", reqs[0].0);
  assert!(reqs[0].0.contains("q=rdma"));
  assert!(reqs[0].0.contains("include_folders=true"));
  assert!(reqs[0].0.contains(&format!("prefer_workspace={pref}")));
}

#[tokio::test]
async fn resolve_path_hits_server_path_endpoint() {
  let (base, seen) = mock_api(vec![Reply::Json(
    200,
    json!({"found": true, "workspace_id": Uuid::nil(), "object_id": Uuid::from_u128(9)}),
  )])
  .await;
  let server = MicaMcp::new(base, "pat".into(), false);
  let res = server
    .mica_resolve_path(Parameters(ResolvePathArgs {
      path: "notes/infra/gpu".into(),
      workspace_id: None,
    }))
    .await
    .unwrap();
  let val = result_json(&res);
  assert_eq!(val["found"], true);
  let reqs = seen.lock().unwrap();
  assert!(reqs[0].0.starts_with("GET /api/paths/resolve?"));
}

#[tokio::test]
async fn batch_read_outline_uses_single_server_post_and_falls_back_on_legacy() {
  let d1 = Uuid::from_u128(1);
  let d2 = Uuid::from_u128(2);
  let (base, seen) = mock_api(vec![Reply::Json(
    200,
    json!({
      "documents": [
        {"document_id": d1, "outline": {"headings": [], "blocks": [], "block_ids": [], "seq": 1}},
        {"document_id": d2, "outline": {"headings": [], "blocks": [], "block_ids": [], "seq": 2}}
      ]
    }),
  )])
  .await;
  let server = MicaMcp::new(base, "pat".into(), false);
  let res = server
    .mica_read_documents(Parameters(ReadDocumentsArgs {
      workspace_id: Uuid::nil(),
      document_ids: vec![d1, d2],
      mode: Some("outline".into()),
    }))
    .await
    .unwrap();
  let val = result_json(&res);
  assert_eq!(val["documents"].as_array().unwrap().len(), 2);
  assert_eq!(val["documents"][1]["outline"]["seq"], 2);
  {
    let reqs = seen.lock().unwrap();
    assert_eq!(reqs.len(), 1, "must be 1 HTTP request");
    assert!(reqs[0].0.starts_with("POST ") && reqs[0].0.contains("/documents/batch-read"));
    assert_eq!(reqs[0].1["mode"], "outline");
  }
  // Also warmed the v2 find_replace capability cache!
  assert_eq!(server.cached_v2_find_replace(), Some(true));

  // Legacy fallback: server ignores `mode` and returns `markdown`.
  let (legacy_base, legacy_seen) = mock_api(vec![
    Reply::Json(
      200,
      json!({"documents": [{"document_id": d1, "markdown": "# Old"}]}),
    ),
    Reply::Json(200, json!({"headings": [], "blocks": [], "seq": 9})),
  ])
  .await;
  let legacy = MicaMcp::new(legacy_base, "pat".into(), false);
  let res2 = legacy
    .mica_read_documents(Parameters(ReadDocumentsArgs {
      workspace_id: Uuid::nil(),
      document_ids: vec![d1],
      mode: Some("outline".into()),
    }))
    .await
    .unwrap();
  assert_eq!(result_json(&res2)["documents"][0]["outline"]["seq"], 9);
  assert_eq!(legacy_seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn create_document_with_path_resolves_workspace_and_warms_cache() {
  let ws = Uuid::from_u128(10);
  let doc = Uuid::from_u128(20);
  let view = Uuid::from_u128(30);
  let (base, seen) = mock_api(vec![
    Reply::Json(200, json!({"found": true, "workspace_id": ws})),
    Reply::Json(
      200,
      json!({
        "ok": true,
        "workspace_id": ws,
        "created_folders": [{"view_id": Uuid::from_u128(40), "name": "gpu"}],
        "results": [{
          "view_id": view,
          "document_id": doc,
          "name": "Checklist",
          "action": "created",
          "seq": 0
        }]
      }),
    ),
  ])
  .await;
  let server = MicaMcp::new(base, "pat".into(), false);
  let res = server
    .mica_create_document(Parameters(CreateDocArgs {
      workspace_id: None,
      name: None,
      markdown: Some("# Checklist\n\nReady".into()),
      parent_view_id: None,
      path: Some("notes/gpu/Checklist".into()),
      create_parents: true,
      on_conflict: Some("replace".into()),
    }))
    .await
    .unwrap();
  assert_ne!(res.is_error, Some(true));
  let val = result_json(&res);
  assert_eq!(val["document_id"], json!(doc));
  assert_eq!(val["action"], "created");
  assert_eq!(
    server.cache_get(doc).as_deref(),
    Some("# Checklist\n\nReady"),
    "create must warm cache"
  );
  let reqs = seen.lock().unwrap();
  assert_eq!(reqs.len(), 2);
  assert!(reqs[1].0.contains("/documents/batch-create"));
  assert_eq!(reqs[1].1["parent_path"], "gpu");
  assert_eq!(reqs[1].1["create_parents"], true);
  assert_eq!(reqs[1].1["on_conflict"], "replace");
}

#[tokio::test]
async fn set_properties_and_dry_run_preserve_cache_on_dry_run() {
  let doc = Uuid::from_u128(77);
  let (base, seen) = mock_api(vec![
    Reply::Json(
      200,
      json!({"ok": true, "dry_run": true, "seq": 3, "properties": []}),
    ),
    Reply::Json(200, json!({"ok": true, "seq": 4, "properties": []})),
  ])
  .await;
  let server = MicaMcp::new(base, "pat".into(), false);
  server.cache_put(doc, "# Cached");

  let mut props = serde_json::Map::new();
  props.insert("status".into(), json!("done"));

  let dry = server
    .mica_set_properties(Parameters(SetPropertiesArgs {
      workspace_id: Uuid::nil(),
      document_id: doc,
      properties: props.clone(),
      expected_seq: Some(3),
      dry_run: true,
    }))
    .await
    .unwrap();
  assert_ne!(dry.is_error, Some(true));
  assert!(
    server.cache_get(doc).is_some(),
    "dry_run must not invalidate warm cache"
  );

  let real = server
    .mica_set_properties(Parameters(SetPropertiesArgs {
      workspace_id: Uuid::nil(),
      document_id: doc,
      properties: props,
      expected_seq: Some(3),
      dry_run: false,
    }))
    .await
    .unwrap();
  assert_ne!(real.is_error, Some(true));
  assert!(
    server.cache_get(doc).is_none(),
    "real write must invalidate warm cache"
  );
  assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn add_image_uploads_local_png_and_handles_dedup() {
  let dir = std::env::temp_dir().join(format!("mica-mcp-img-{}", Uuid::new_v4().simple()));
  std::fs::create_dir_all(&dir).unwrap();
  let img_path = dir.join("diagram.png");
  let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-payload";
  std::fs::write(&img_path, png_bytes).unwrap();

  let ws = Uuid::from_u128(5);
  let file_id = Uuid::from_u128(55);

  // Case 1: full presign -> PUT -> complete flow.
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());
  let put_url = format!("{base}/s3/upload-target");
  let seen: Seen = Arc::new(Mutex::new(Vec::new()));
  let log = seen.clone();
  tokio::spawn(async move {
    let replies = vec![
      (
        200,
        json!({
          "object_key": "ws/hash.png",
          "upload": {
            "upload_url": put_url,
            "method": "PUT",
            "if_none_match": "*",
            "checksum_sha256": "abc123==",
            "content_type": "image/png"
          }
        }),
      ),
      (200, json!({})),
      (
        200,
        json!({
          "file": {"id": file_id, "original_name": "diagram.png", "byte_size": png_bytes.len() as i64},
          "download_url": "http://example/dl"
        }),
      ),
    ];
    for (status, val) in replies {
      let (socket, _) = listener.accept().await.unwrap();
      let mut reader = BufReader::new(socket);
      let mut req_line = String::new();
      reader.read_line(&mut req_line).await.unwrap();
      let mut len = 0usize;
      loop {
        let mut h = String::new();
        reader.read_line(&mut h).await.unwrap();
        if h == "\r\n" {
          break;
        }
        if let Some((k, v)) = h.split_once(':')
          && k.eq_ignore_ascii_case("content-length")
        {
          len = v.trim().parse().unwrap_or(0);
        }
      }
      let mut body = vec![0u8; len];
      if len > 0 {
        reader.read_exact(&mut body).await.unwrap();
      }
      log.lock().unwrap().push((
        req_line.trim_end().to_string(),
        serde_json::from_slice(&body).unwrap_or(Value::Null),
      ));
      let s = val.to_string();
      let resp = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{s}",
        s.len()
      );
      reader.get_mut().write_all(resp.as_bytes()).await.unwrap();
    }
  });

  let server = MicaMcp::new(base, "pat".into(), false);
  let res = server
    .mica_add_image(Parameters(AddImageArgs {
      workspace_id: ws,
      url: None,
      file_path: Some(img_path.to_string_lossy().to_string()),
    }))
    .await
    .unwrap();
  assert_ne!(res.is_error, Some(true));
  let val = result_json(&res);
  assert_eq!(val["file_id"], json!(file_id));
  assert_eq!(
    val["markdown"],
    format!("![diagram.png](/api/workspaces/{ws}/files/{file_id}/blob/diagram.png)")
  );
  {
    let reqs = seen.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[0].0.contains("/files/presign"));
    assert!(reqs[1].0.starts_with("PUT /s3/upload-target"));
    assert!(reqs[2].0.contains("/files/complete"));
  }

  // Case 2: dedup hit (`existing`) skips PUT and complete (1 HTTP call total!).
  let (dedup_base, dedup_seen) = mock_api(vec![Reply::Json(
    200,
    json!({
      "object_key": "ws/hash.png",
      "existing": {
        "file": {"id": file_id, "original_name": "diagram.png", "byte_size": png_bytes.len() as i64},
        "download_url": "http://example/dl"
      }
    }),
  )])
  .await;
  let dedup_server = MicaMcp::new(dedup_base, "pat".into(), false);
  let dedup_res = dedup_server
    .mica_add_image(Parameters(AddImageArgs {
      workspace_id: ws,
      url: None,
      file_path: Some(img_path.to_string_lossy().to_string()),
    }))
    .await
    .unwrap();
  assert_ne!(dedup_res.is_error, Some(true));
  assert_eq!(
    dedup_seen.lock().unwrap().len(),
    1,
    "dedup skips PUT & complete"
  );

  let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn idempotent_get_retries_after_stale_connection_drop() {
  let (base, seen) = mock_api(vec![
    Reply::Drop,
    Reply::Json(
      200,
      json!({"workspaces": [{"id": Uuid::nil(), "name": "notes"}]}),
    ),
  ])
  .await;
  let server = MicaMcp::new(base, "pat".into(), false);
  let res = server.mica_list_workspaces().await.unwrap();
  assert_ne!(res.is_error, Some(true));
  assert_eq!(
    seen.lock().unwrap().len(),
    2,
    "GET must transparently retry once after stale-connection drop"
  );
}

#[tokio::test]
async fn list_pages_reuses_cached_tree_on_304_etag() {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());
  let seen_inm: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
  let log = seen_inm.clone();
  tokio::spawn(async move {
    for step in 0..2 {
      let (socket, _) = listener.accept().await.unwrap();
      let mut reader = BufReader::new(socket);
      let mut req_line = String::new();
      reader.read_line(&mut req_line).await.unwrap();
      let mut inm = None;
      loop {
        let mut h = String::new();
        reader.read_line(&mut h).await.unwrap();
        if h == "\r\n" {
          break;
        }
        if let Some((k, v)) = h.split_once(':')
          && k.eq_ignore_ascii_case("if-none-match")
        {
          inm = Some(v.trim().to_string());
        }
      }
      log.lock().unwrap().push(inm);
      let resp = if step == 0 {
        let body = json!({
          "views": [{
            "id": Uuid::from_u128(1),
            "object_id": Uuid::from_u128(2),
            "object_type": "document",
            "name": "Cached Page"
          }]
        })
        .to_string();
        format!(
          "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v1-hash\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
          body.len()
        )
      } else {
        "HTTP/1.1 304 Not Modified\r\nETag: \"v1-hash\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
          .to_string()
      };
      reader.get_mut().write_all(resp.as_bytes()).await.unwrap();
    }
  });

  let server = MicaMcp::new(base, "pat".into(), false);
  let args = || {
    Parameters(ListPagesArgs {
      workspace_id: Uuid::nil(),
      parent_view_id: None,
      depth: None,
      limit: None,
      offset: None,
      with_stats: false,
    })
  };
  let first = server.mica_list_pages(args()).await.unwrap();
  assert_eq!(result_json(&first)["pages"][0]["name"], "Cached Page");
  let second = server.mica_list_pages(args()).await.unwrap();
  assert_eq!(result_json(&second)["pages"][0]["name"], "Cached Page");
  let inms = seen_inm.lock().unwrap();
  assert_eq!(inms.as_slice(), &[None, Some("\"v1-hash\"".to_string())]);
}

#[tokio::test]
async fn read_document_include_seq_and_backlinks_graph_and_rename_icon() {
  let ws = Uuid::from_u128(1);
  let view = Uuid::from_u128(2);
  let doc = Uuid::from_u128(3);
  let (base, seen) = mock_api(vec![
    Reply::Json(200, json!({"markdown": "# Hello", "seq": 17})),
    Reply::Json(
      200,
      json!({"backlinks": [{"view_id": view, "name": "Ref"}]}),
    ),
    Reply::Json(200, json!({"nodes": [], "edges": []})),
    Reply::Json(
      200,
      json!({"view": {"id": view, "name": "New", "icon": "📗"}}),
    ),
  ])
  .await;
  let server = MicaMcp::new(base, "pat".into(), false);

  let read = server
    .mica_read_document(Parameters(ReadDocArgs {
      workspace_id: ws,
      document_id: doc,
      offset: None,
      limit: None,
      section: None,
      refresh: false,
      include_seq: true,
    }))
    .await
    .unwrap();
  let read_val = result_json(&read);
  assert_eq!(read_val["markdown"], "# Hello");
  assert_eq!(read_val["seq"], 17);

  let bl = server
    .mica_get_backlinks(Parameters(ViewArg {
      workspace_id: ws,
      view_id: view,
    }))
    .await
    .unwrap();
  assert_eq!(result_json(&bl)["backlinks"][0]["name"], "Ref");

  let gr = server
    .mica_get_graph(Parameters(WorkspaceArg { workspace_id: ws }))
    .await
    .unwrap();
  assert!(result_json(&gr)["nodes"].is_array());

  let ren = server
    .mica_rename(Parameters(RenameArgs {
      workspace_id: ws,
      view_id: view,
      name: "New".into(),
      icon: Some("📗".into()),
    }))
    .await
    .unwrap();
  assert_eq!(result_json(&ren)["icon"], "📗");

  let reqs = seen.lock().unwrap();
  assert!(reqs[0].0.contains("include_seq=true"));
  assert!(reqs[1].0.contains("/backlinks"));
  assert!(reqs[2].0.contains("/graph"));
  assert_eq!(reqs[3].1["icon"], "📗");
}
