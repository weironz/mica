//! One-click Web authorization page (`GET /clipper/authorize`) for Mica Web Clipper.
//!
//! Runs same-origin with the Mica API so an already signed-in browser session
//! (`HttpOnly` cookie) can mint a revocable Personal Access Token (`POST /api/auth/tokens`)
//! with a single explicit confirmation click — no manual PAT copy-paste needed.
//!
//! Security properties:
//! - Strict per-request CSP nonce (`script-src 'nonce-...'`), `frame-ancestors 'none'`,
//!   `X-Frame-Options: DENY`, `Cache-Control: no-store`.
//! - Never places the minted PAT in any URL query/hash or server log.
//! - The minted secret is placed into a one-shot DOM `<script type="application/json">`
//!   node bound to the caller-supplied `state` so the extension tab watcher can harvest
//!   and immediately erase it (with a manual copy fallback if opened outside the extension).

use axum::{
  Router,
  http::header,
  response::{Html, IntoResponse, Response},
  routing::get,
};
use uuid::Uuid;

use crate::AppState;

pub fn router() -> Router<AppState> {
  Router::new().route("/clipper/authorize", get(authorize_page))
}

async fn authorize_page() -> Response {
  let nonce = Uuid::new_v4().simple().to_string();
  let csp = format!(
    "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; \
     connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'"
  );

  let html = format!(
    r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>授权 Mica Web Clipper · Mica</title>
  <style nonce="{nonce}">
    :root {{ --bg:#f5f4f0; --card:#fff; --border:#e4e1da; --text:#22201d; --muted:#6c6860; --accent:#5464e8; --accent-h:#4453d4; }}
    * {{ box-sizing:border-box; }}
    body {{ margin:0; min-height:100vh; display:flex; align-items:center; justify-content:center; padding:24px;
      background:var(--bg); color:var(--text); font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif; }}
    .card {{ width:100%; max-width:420px; background:var(--card); border:1px solid var(--border);
      border-radius:14px; padding:26px 24px; box-shadow:0 12px 32px rgba(24,22,18,.08); }}
    h1 {{ margin:0 0 6px; font-size:19px; }}
    .sub {{ margin:0 0 18px; color:var(--muted); font-size:13px; line-height:1.55; }}
    .box {{ background:#faf9f6; border:1px solid var(--border); border-radius:9px; padding:12px 14px; margin-bottom:14px; font-size:13px; }}
    label {{ display:block; font-size:12px; color:var(--muted); margin-bottom:5px; font-weight:500; }}
    input {{ width:100%; height:36px; border:1px solid var(--border); border-radius:7px; padding:0 10px; font-size:13.5px; color:var(--text); }}
    input:focus {{ outline:none; border-color:var(--accent); }}
    .row {{ display:flex; gap:8px; margin-top:14px; }}
    button, a.btn {{ flex:1; height:36px; border-radius:8px; border:1px solid transparent; font-size:13.5px; font-weight:600;
      cursor:pointer; display:inline-flex; align-items:center; justify-content:center; text-decoration:none; }}
    .pri {{ background:var(--accent); color:#fff; }}
    .pri:hover:not(:disabled) {{ background:var(--accent-h); }}
    .pri:disabled {{ opacity:.55; cursor:not-allowed; }}
    .sec {{ background:#fff; border-color:var(--border); color:var(--text); }}
    .ok {{ background:#edf7f0; border:1px solid #b6dfc2; color:#1c6b36; padding:10px 12px; border-radius:8px; font-size:13px; margin-bottom:12px; }}
    .err {{ background:#fef0f0; border:1px solid #f3bcbc; color:#a52424; padding:10px 12px; border-radius:8px; font-size:13px; margin-bottom:12px; }}
    .token-box {{ font-family:Consolas,monospace; font-size:12px; word-break:break-all; background:#f3f2ee; padding:8px 10px; border-radius:6px; margin-top:8px; }}
    .note {{ margin-top:4px; color:var(--muted); }}
    .hidden {{ display:none !important; }}
  </style>
</head>
<body>
  <main class="card">
    <h1>连接 Mica Web Clipper</h1>
    <p class="sub" id="subtitle">正在检查当前浏览器的 Mica 登录状态…</p>
    <div id="msg-err" class="err hidden"></div>
    <div id="msg-ok" class="ok hidden"></div>

    <section id="view-login" class="hidden">
      <div class="box">当前浏览器尚未登录此 Mica 实例。请先登录账号，再回来点击重新检查。</div>
      <div class="row">
        <a class="btn pri" href="/" target="_blank" rel="noopener">前往登录 Mica</a>
        <button class="sec" id="btn-recheck" type="button">重新检查</button>
      </div>
    </section>

    <section id="view-confirm" class="hidden">
      <div class="box">
        <div><strong>账号：</strong><span id="user-email">-</span></div>
        <div class="note">授权后将签发一个仅用于网页剪藏的个人 API 令牌（可随时在「设置 → 账户 → API 令牌」吊销）。</div>
      </div>
      <label for="token-name">令牌名称</label>
      <input id="token-name" type="text" maxlength="64" />
      <div class="row">
        <button class="pri" id="btn-approve" type="button">确认授权并连接</button>
      </div>
    </section>

    <section id="view-done" class="hidden">
      <div class="box">
        <div id="done-hint">授权成功！正在将连接配置交回 Mica Web Clipper 扩展，你也可以手动复制下方一次性令牌：</div>
        <div id="token-out" class="token-box"></div>
      </div>
      <div class="row">
        <button class="sec" id="btn-copy" type="button">复制令牌</button>
      </div>
    </section>
  </main>

  <script nonce="{nonce}">
    (function () {{
      const params = new URLSearchParams(window.location.search);
      const rawState = (params.get('state') || '').trim();
      const state = /^[A-Za-z0-9_-]{{8,128}}$/.test(rawState) ? rawState : '';
      const clientLabel = (params.get('client') || 'Mica Web Clipper').trim().slice(0, 40) || 'Mica Web Clipper';

      const $ = (id) => document.getElementById(id);
      const subtitle = $('subtitle');
      const errEl = $('msg-err');
      const okEl = $('msg-ok');
      const viewLogin = $('view-login');
      const viewConfirm = $('view-confirm');
      const viewDone = $('view-done');
      const tokenNameInput = $('token-name');
      const btnApprove = $('btn-approve');

      const today = new Date().toISOString().slice(0, 10);
      tokenNameInput.value = clientLabel + ' (' + today + ')';

      function showErr(text) {{
        errEl.textContent = text;
        errEl.classList.remove('hidden');
      }}
      function clearErr() {{
        errEl.classList.add('hidden');
        errEl.textContent = '';
      }}

      const getMe = () => fetch('/api/auth/me', {{ credentials: 'include' }});

      // The refresh cookie is single-use and shared with every open Mica tab, so
      // take the web app's own lock and leave its timestamp: two tabs spending
      // the same cookie reads as token theft and signs the user out everywhere.
      async function refreshSession() {{
        const current = await getMe();
        if (current.status !== 401) return current;
        const refreshed = await fetch('/api/auth/refresh', {{
          method: 'POST',
          credentials: 'include',
          headers: {{ 'Content-Type': 'application/json' }},
          body: '{{}}',
        }});
        if (!refreshed.ok) return current;
        try {{ localStorage.setItem('mica_auth_refreshed_at', String(Date.now())); }} catch {{}}
        return getMe();
      }}

      let currentEmail = '';

      async function checkSession() {{
        clearErr();
        viewLogin.classList.add('hidden');
        viewConfirm.classList.add('hidden');
        subtitle.textContent = '正在检查当前浏览器的 Mica 登录状态…';

        let res = await getMe();
        if (res.status === 401) {{
          res = navigator.locks
            ? await navigator.locks.request('mica_auth_refresh:' + window.location.origin, refreshSession)
            : await refreshSession();
        }}
        if (!res.ok) {{
          subtitle.textContent = '请先登录你的 Mica 账号以完成一键授权。';
          viewLogin.classList.remove('hidden');
          return;
        }}
        const data = await res.json();
        currentEmail = (data && (data.email || (data.user && data.user.email))) || '';
        $('user-email').textContent = currentEmail || '已登录账号';
        subtitle.textContent = '确认后将把此服务器自动添加到 ' + clientLabel + '。';
        viewConfirm.classList.remove('hidden');
      }}

      $('btn-recheck').addEventListener('click', () => void checkSession());

      btnApprove.addEventListener('click', async () => {{
        clearErr();
        btnApprove.disabled = true;
        btnApprove.textContent = '正在签发令牌…';
        try {{
          const name = tokenNameInput.value.trim() || clientLabel;
          const res = await fetch('/api/auth/tokens', {{
            method: 'POST',
            credentials: 'include',
            headers: {{ 'Content-Type': 'application/json' }},
            body: JSON.stringify({{ name, scopes: ['read', 'write'] }}),
          }});
          if (!res.ok) {{
            const err = await res.json().catch(() => ({{}}));
            throw new Error(err.message || ('HTTP ' + res.status));
          }}
          const created = await res.json();
          const token = created.token || '';
          if (!token) throw new Error('服务端未返回令牌');

          const payload = {{
            state,
            baseUrl: window.location.origin,
            token,
            email: currentEmail,
            name: window.location.host,
          }};
          const carrier = document.createElement('script');
          carrier.id = 'mica-clipper-auth-result';
          carrier.type = 'application/json';
          carrier.textContent = JSON.stringify(payload);
          document.body.appendChild(carrier);

          viewConfirm.classList.add('hidden');
          viewDone.classList.remove('hidden');
          okEl.textContent = '已签发剪藏专用令牌，扩展将自动读取并完成配置。';
          okEl.classList.remove('hidden');
          subtitle.textContent = '授权完成';
          $('token-out').textContent = token;

          $('btn-copy').addEventListener('click', async () => {{
            try {{
              await navigator.clipboard.writeText(token);
              $('btn-copy').textContent = '已复制 ✓';
            }} catch {{
              showErr('复制失败，请手动选中上方令牌复制');
            }}
          }});
        }} catch (e) {{
          showErr('授权失败：' + (e && e.message ? e.message : String(e)));
          btnApprove.disabled = false;
          btnApprove.textContent = '确认授权并连接';
        }}
      }});

      void checkSession();
    }})();
  </script>
</body>
</html>"#
  );

  (
    [
      (header::CONTENT_TYPE, "text/html; charset=utf-8"),
      (header::CACHE_CONTROL, "no-store"),
      (header::X_FRAME_OPTIONS, "DENY"),
      (header::CONTENT_SECURITY_POLICY, csp.as_str()),
    ],
    Html(html),
  )
    .into_response()
}

#[cfg(test)]
mod tests {
  use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
  };
  use tower::ServiceExt;

  use super::authorize_page;

  #[tokio::test]
  async fn authorize_page_serves_locked_down_html_with_nonce_csp() {
    let app = axum::Router::new().route("/clipper/authorize", axum::routing::get(authorize_page));
    let res = app
      .oneshot(
        Request::builder()
          .uri("/clipper/authorize?state=abcdefgh1234")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
      res.headers().get(header::CACHE_CONTROL).unwrap(),
      "no-store"
    );
    assert_eq!(res.headers().get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
    let csp = res
      .headers()
      .get(header::CONTENT_SECURITY_POLICY)
      .unwrap()
      .to_str()
      .unwrap();
    assert!(csp.contains("frame-ancestors 'none'"), "csp={csp}");
    assert!(csp.contains("script-src 'nonce-"), "csp={csp}");
    assert!(!csp.contains("unsafe-inline"), "csp={csp}");

    let body = to_bytes(res.into_body(), 128 * 1024).await.unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("/api/auth/tokens"));
    assert!(html.contains("mica-clipper-auth-result"));
    // The nonce CSP drops inline style attributes.
    assert!(!html.contains("style=\""));
  }
}
