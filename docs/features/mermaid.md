# Mermaid 图表渲染

> 状态：**已实现并三端统一（纯 Rust `merman` 引擎）** · 更新日期：2026-11-30（随 Flutter 客户端退役改写为纯 Rust 客户端链路）

## 1. 架构定位与选型

Mica **不使用** JavaScript 版 [`mermaid-js/mermaid`](https://github.com/mermaid-js/mermaid)（无浏览器 DOM 依赖、无 Node.js、无 `mermaid.min.js`）。所有平台的 ```` ```mermaid ```` 代码块统一由**纯 Rust 引擎 [`merman`](https://crates.io/crates/merman)（`0.7`，`render` 特性）**渲染为 SVG：

- **数据模型不变**：Mermaid 在文档模型里仍是普通 `code_block`（`data.language == "mermaid"`），Markdown round-trip 字节保持原样；光标移入块内编辑源码，移出后展示渲染结果（亦支持在预览/源码之间切换）。
- **单一真相源**：服务端 HTML 导出/公开分享、桌面/移动端编辑器、Web 端编辑器全部调用 `crates/md-core` 中同一份 `render_mermaid_svg_with_id` / `render_mermaid_svg` 入口，避免三端排版与语法解析分叉。

### 为什么不用 `mermaid-js/mermaid`

| 维度 | `mermaid-js/mermaid`（已弃用） | 纯 Rust `merman`（现方案） |
| --- | --- | --- |
| 运行时依赖 | 强依赖浏览器 DOM 测字与布局 | 零 JS / 零浏览器依赖，可在服务端、原生桌面、WASM 同构运行 |
| HTML 导出 / 分享页 | 服务端无法直接离线出图 | Rust 原生直接内联 `<div class="mermaid"><svg>…</svg></div>` |
| 平台一致性 | Web（JS）与桌面（Rust）容易出现渲染差异 | 服务端、桌面、Web 三端同一引擎 |
| 已知取舍 | 语法覆盖最全，但仅限浏览器 | 极少数冷门/最新 Mermaid 语法可能不支持（失败时安全降级显示源码）；Web 按需 WASM 包约 1.90 MB gzip（普通页面零下载） |

---

## 2. 三端调用链路

```text
                       crates/md-core (feature = "render-mermaid")
                       render_mermaid_svg_with_id / render_mermaid_svg
                       merman::render::HeadlessRenderer + SvgPipeline::resvg_safe()
                                 │
          ┌──────────────────────┼───────────────────────────┐
          ▼                      ▼                           ▼
   服务端 / 导出 / 分享        原生桌面客户端                  Web 客户端（wasm32）
   crates/md-core/src/      clients/mica_rust 直接链接      crates/md-wasm/src/preview.rs
   html/html.rs             mica-md（render 特性）同步调用   (feature = "preview-mermaid")
   直接内联 SVG                     │                       按需加载 /mica_preview/mermaid.{js,wasm}
                                    └───────────┬───────────────┘
                                                ▼
                       clients/mica_rust/src/preview_render.rs
                       render_mermaid_cached(src, dark)：按 (主题, 源码) 缓存 SVG，
                       mermaid_host_theme(dark) → MermaidHostTheme
                                                ▼
                       clients/mica_rust/src/block_atomic_views.rs
                       render_mermaid_block_view：经 atomic_blocks 注册表挂接，
                       NSH SVG 渲染器直接绘制矢量（无位图光栅化步骤）
```

### 2.1 Rust 核心层

- **依赖声明**：[crates/md-core/Cargo.toml](../../crates/md-core/Cargo.toml) 定义可选特性 `render-mermaid = ["dep:merman"]`（由 `render` 特性汇总开启）。
- **核心渲染**：[crates/md-core/src/render.rs](../../crates/md-core/src/render.rs)
  - `MermaidHostTheme`：接收宿主调色板（`dark`、`canvas`、`surface`、`surface_alt`、`text`、`subtle_text`、`border`、`line`、`error`、`warning`、`success`），构造 `HostThemeProfile` 传给 `HeadlessRenderer::new().with_strict_parsing().with_diagram_id(id)`。
  - 使用 `SvgPipeline::resvg_safe()` 输出不依赖浏览器 CSS/HTML `<foreignObject>` 的安全 SVG。
  - 解析或渲染失败返回 `None`（不 panic，不阻塞页面）。
- **HTML 导出与公开分享**：[crates/md-core/src/html/html.rs](../../crates/md-core/src/html/html.rs)
  - 遇到 `language == "mermaid"` 代码块时以块 ID 派生的 `mermaid_id(&block.id)` 调用 `render_mermaid_svg_with_id`（`theme: None`，使用 merman 默认浅色导出主题）。
  - 渲染成功输出 `<div class="mermaid"><svg>…</svg></div>`；失败则回退为原始 `<pre><code class="language-mermaid">`。

### 2.2 原生桌面客户端

- [clients/mica_rust/Cargo.toml](../../clients/mica_rust/Cargo.toml) 在非 wasm 目标上开启 `mica-md` 的 `render` 特性，[preview_render.rs](../../clients/mica_rust/src/preview_render.rs) 同步调用 `mica_md::render_mermaid_svg(src, Some(&mermaid_host_theme(dark)))`，结果按 `(dark, 源码)` 缓存（上限 64 条）。

### 2.3 Web 客户端（按需 WASM）

- Web 目标的 `mica-md` 只开 `render-board`，首包（≤ 4.0 MiB Brotli-11）不含 merman。
- 首次遇到 Mermaid 块时，`preview_render.rs` 调用 `window.__micaPreviewRenderMermaid`，由 [index.html](../../clients/mica_rust/web/index.html) 动态 `import('./mica_preview/mermaid.js')` 并加载 `mermaid_bg.wasm`；渲染完成后写入同一缓存并递增 `preview_rev()`，订阅它的视图重绘。不含 Mermaid 的页面零 `/mica_preview/*` 请求。
- [scripts/build-web-rust.sh](../../scripts/build-web-rust.sh) 从 `crates/md-wasm` 的 `preview-mermaid` 特性构建该模块（`wasm-opt -Oz`），硬预算 **2 MiB**（gzip -n -9）。

## 3. 主题与编辑器呈现

- **宿主主题映射**：`preview_render::mermaid_host_theme(dark)` 给出浅/深两套调色板，原生与 Web 共用；merman 直接输出已着色的 SVG，不再需要旧客户端的 CSS 内联与箭头合成后处理。
- **编辑器块**：Mermaid 在文档模型里仍是 `code_block`（`data.language == "mermaid"`）。[block_atomic_views.rs](../../clients/mica_rust/src/block_atomic_views.rs) 的 `render_mermaid_block_view` 在预览态绘制 SVG（`parse_svg_aspect_size` 按 viewBox 计算尺寸），提供复制源码按钮；预览未就绪或渲染失败时显示语法高亮源码。

---

## 4. 验证与回归门禁

- **Rust 导出测试**：[crates/markdown/tests/render_export.rs](../../crates/markdown/tests/render_export.rs)（正常 Mermaid 转内联 SVG、非法源码回退代码块）、[crates/md-core/tests/public_api.rs](../../crates/md-core/tests/public_api.rs)。
- **客户端**：`clients/mica_rust/tests/app_flows/editor_core.rs` 的无界面流程覆盖 Mermaid 块的插入与预览。
- **Web 构建门禁**：`scripts/build-web-rust.sh` 强制 Mermaid 按需 WASM ≤ 2 MiB；`scripts/web-entry-cache-check.sh` 校验入口缓存头、wasm MIME，并确认已退役的 `mermaid.min.js` 等旧 JS 资源返回 404。
