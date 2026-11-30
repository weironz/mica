# 品牌资产

**`mica-logo.svg` 是唯一的源。** 应用里每一处标志都直接用它,或是它的逐字节拷贝。

> 这个目录不放位图导出或旧稿。它们迟早会被当成输入,而 SVG 一换就成了错的。
> 要回看历史用 `git log -- assets/`。

## 它怎么变成应用里的图标

```
assets/mica-logo.svg
   │
   ├─ clients/mica_rust/src/mica_icons.rs      include_str! 编译进客户端(登录页 / 关于 / 工作区切换器)
   │
   ├─ clients/mica_rust/web/favicon.svg        逐字节拷贝(标签页图标必须早于 wasm 应用存在)
   │     └─ 守护:mica_icons::tests::web_favicon_is_a_byte_copy_of_the_logo_source
   │
   └─ clients/mica_rust/assets/app_icon.ico    Windows 任务栏 / exe / 安装包图标(16–256 七帧)
         └─ build.rs 嵌入为 Win32 资源 ID 1;tests/windows_app_icon.rs 校验能被 LoadIconW 读到
```

## 改了 SVG 之后

```bash
cp assets/mica-logo.svg clients/mica_rust/web/favicon.svg
pipx run scripts/build-app-icon.py
```

`cargo test --manifest-path clients/mica_rust/Cargo.toml` 会在 favicon 没跟上时失败。

脚本用固定版本的 resvg 从矢量源分别绘制 16、24、32、48、64、128、256 像素七帧，再打包成 ICO。
光栅器仅用于品牌资产生成和核对。CI 执行 `pipx run scripts/build-app-icon.py --check` 检查提交的图标。

## 渲染边界

客户端内嵌的 SVG 由 NSH 的 SVG 渲染器绘制。层次用 `linearGradient` / `radialGradient` 和
实体路径做,不要依赖 `<filter>` 模糊做辉光 —— 不保证所有出口都支持。
