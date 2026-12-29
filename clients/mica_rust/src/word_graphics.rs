//! Offline PNGs for Word, rendered by the same engines as the editor previews.
//! Logical dimensions are CSS pixels. Raster resolution is independent of Word layout.

use crate::i18n::t;
use mica_docx::{GraphicKey, GraphicKind, WordGraphic};

const MATH_COLOR: &str = "#18181b";
// Half-points to CSS pixels at 96 dpi.
const EM_PX: f64 = mica_docx::BODY_FONT_HALF_POINTS as f64 * 2.0 / 3.0;
// Three samples per logical pixel, up to approximately one full printed page at 300 dpi.
const MAX_RASTER_SIDE: f64 = 3200.0;

pub async fn render_word_graphic(key: &GraphicKey) -> Result<WordGraphic, String> {
  let source = key.source.trim();
  let (svg, metrics) = match key.kind {
    GraphicKind::Mermaid => {
      if source.is_empty() {
        return Err(t!("Mermaid 源码为空").into());
      }
      #[cfg(not(target_arch = "wasm32"))]
      let svg = crate::preview_render::render_mermaid_cached(source, false);
      #[cfg(target_arch = "wasm32")]
      let svg = {
        let theme = serde_json::to_string(&crate::preview_render::mermaid_host_theme(false))
          .map_err(|e| e.to_string())?;
        crate::preview_render::call_js_preview_mermaid(source, &theme).await
      };
      (svg.ok_or(t!("无法绘制 Mermaid 图"))?, None)
    }
    GraphicKind::Board => {
      let theme = crate::atomic_blocks::board_svg_theme(false);
      (
        mica_board::render_board_json_svg(source, Some(&theme)).ok_or(t!("无法绘制画板"))?,
        None,
      )
    }
    GraphicKind::InlineMath | GraphicKind::DisplayMath => {
      let display = matches!(key.kind, GraphicKind::DisplayMath);
      #[cfg(not(target_arch = "wasm32"))]
      let math = crate::preview_render::render_math_cached(source, display, MATH_COLOR);
      #[cfg(target_arch = "wasm32")]
      let math = crate::preview_render::call_js_preview_math(source, display, MATH_COLOR)
        .await
        .and_then(|s| crate::preview_render::decode_math_svg_json(&s));
      let math = math.ok_or(t!("无法排版公式"))?;
      (
        math.svg,
        Some((
          math.width * EM_PX,
          math.height * EM_PX,
          (!display).then_some(math.baseline * EM_PX),
        )),
      )
    }
    GraphicKind::Image => return Err(t!("普通图片需要先读取文件内容").into()),
  };
  let (width, height, baseline) = match metrics {
    Some(metrics) => metrics,
    None => {
      let (w, h) =
        crate::block_atomic_views::svg_view_box_size(&svg).ok_or(t!("图形缺少有效边界"))?;
      (f64::from(w), f64::from(h), None)
    }
  };
  if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
    return Err(t!("图形尺寸无效").into());
  }
  let scale = (MAX_RASTER_SIDE / width.max(height)).min(3.0);
  let pixels = (
    (width * scale).round().max(1.0) as u32,
    (height * scale).round().max(1.0) as u32,
  );
  let (png, _, _) = platform::rasterize(svg.as_bytes(), "image/svg+xml", Some(pixels)).await?;
  Ok(WordGraphic {
    png,
    width_px: width,
    height_px: height,
    baseline_px: baseline,
  })
}

/// Read the first frame of an ordinary image at its native resolution and retain transparency.
pub async fn word_image_from_bytes(bytes: &[u8], mime: &str) -> Result<WordGraphic, String> {
  let mime = if mime.is_empty() || mime == "application/octet-stream" {
    crate::clipboard_platform::mime_for_image(bytes, "")
  } else {
    mime
  };
  let (png, width, height) = platform::rasterize(bytes, mime, None).await?;
  Ok(WordGraphic {
    png,
    width_px: f64::from(width),
    height_px: f64::from(height),
    baseline_px: None,
  })
}

#[cfg(not(target_arch = "wasm32"))]
mod platform {
  use crate::i18n::{t, tf};
  use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
  use std::io::Cursor;

  pub(super) async fn rasterize(
    bytes: &[u8],
    mime: &str,
    size: Option<(u32, u32)>,
  ) -> Result<(Vec<u8>, u32, u32), String> {
    let bytes = bytes.to_vec();
    let is_svg = mime == "image/svg+xml";
    mica_client::net::run_blocking(move || {
      let image = if is_svg {
        // NSH applies the editor's SVG/CSS compatibility and system-font fallback.
        let mut raster = match size {
          Some((w, h)) => nsh_core::svg::rasterize(&bytes, w.max(h)),
          None => nsh_core::svg::rasterize_scaled(&bytes, 1.0),
        }
        .map_err(|e| tf!("SVG 光栅化失败：{e:?}", "Could not render the SVG: {e:?}"))?;
        // NSH pixels are premultiplied; PNG stores straight RGBA.
        for rgba in raster.pixels.as_chunks_mut::<4>().0 {
          let a = u32::from(rgba[3]);
          if a > 0 && a < 255 {
            for c in &mut rgba[..3] {
              *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
          }
        }
        DynamicImage::ImageRgba8(
          RgbaImage::from_raw(raster.width, raster.height, raster.pixels)
            .ok_or(t!("无效的 RGBA 图像"))?,
        )
      } else {
        let mut decoder = ImageReader::new(Cursor::new(&bytes))
          .with_guessed_format()
          .map_err(|e| e.to_string())?
          .into_decoder()
          .map_err(|e| e.to_string())?;
        let orientation = decoder.orientation().map_err(|e| e.to_string())?;
        let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
        // Screenshots already are a Word-native format. Validate the decoder
        // read all pixels, then keep the original PNG and its color profile.
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
          && orientation == image::metadata::Orientation::NoTransforms
        {
          let (w, h) = (image.width(), image.height());
          return Ok((bytes, w, h));
        }
        image.apply_orientation(orientation);
        image
      };
      let mut output = Cursor::new(Vec::new());
      image
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
      Ok((output.into_inner(), image.width(), image.height()))
    })
    .await
  }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
  use super::*;
  use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread::{self, Thread},
  };

  struct ThreadWaker(Thread);
  impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
      self.0.unpark();
    }
    fn wake_by_ref(self: &Arc<Self>) {
      self.0.unpark();
    }
  }

  fn native_result<T>(future: impl Future<Output = T>) -> T {
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = pin!(future);
    loop {
      match fut.as_mut().poll(&mut cx) {
        Poll::Ready(value) => return value,
        Poll::Pending => thread::park(),
      }
    }
  }

  #[test]
  fn generated_word_pngs_have_pixels_and_inline_math_baseline() {
    let board = mica_board::starter_board_json("mindmap");
    for (kind, source) in [
      (GraphicKind::Mermaid, "graph LR\n A[开始] --> B[验收]"),
      (GraphicKind::Board, board.as_str()),
      (GraphicKind::DisplayMath, r"\frac{a}{b}"),
      (GraphicKind::InlineMath, "x_i"),
    ] {
      let graphic = native_result(render_word_graphic(&GraphicKey {
        kind,
        source: source.to_owned(),
      }))
      .unwrap();
      let raster = image::load_from_memory_with_format(&graphic.png, image::ImageFormat::Png)
        .unwrap()
        .to_rgba8();
      assert!(raster.pixels().any(|p| p[3] > 0 && p[0] < 160));
      let expected = graphic.width_px / graphic.height_px;
      let actual = f64::from(raster.width()) / f64::from(raster.height());
      assert!(
        (1.0 - actual / expected).abs() < 0.04,
        "{kind:?}: {actual} vs {expected}"
      );
      if matches!(kind, GraphicKind::InlineMath) {
        let baseline = graphic.baseline_px.unwrap();
        assert!(baseline > 0.0 && baseline < graphic.height_px);
      } else {
        assert!(graphic.baseline_px.is_none());
      }
    }
  }

  #[test]
  fn word_svg_image_keeps_translucent_color_in_straight_alpha_png() {
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='2' height='1'><rect width='1' height='1' fill='red' fill-opacity='.5'/></svg>";
    let graphic = native_result(word_image_from_bytes(svg, "image/svg+xml")).unwrap();
    assert_eq!((graphic.width_px, graphic.height_px), (2.0, 1.0));
    let raster = image::load_from_memory(&graphic.png).unwrap().to_rgba8();
    let pixel = raster.get_pixel(0, 0).0;
    assert_eq!(&pixel[..3], &[255, 0, 0]);
    assert!((127..=128).contains(&pixel[3]));
    assert_eq!(raster.get_pixel(1, 0)[3], 0);
    let copied = native_result(word_image_from_bytes(&graphic.png, "image/png")).unwrap();
    assert_eq!(copied.png, graphic.png);
    assert!(native_result(word_image_from_bytes(b"bad image", "image/png")).is_err());
  }

  #[test]
  fn word_svg_from_cas_is_detected_past_xml_preamble_without_a_mime_or_filename() {
    let svg = format!(
      "\u{feff}<?xml version='1.0'?><!--{}--><svg xmlns='http://www.w3.org/2000/svg' width='32' height='15'><rect width='32' height='15'/></svg>",
      "x".repeat(300)
    );
    let image = native_result(word_image_from_bytes(svg.as_bytes(), "")).unwrap();
    assert_eq!((image.width_px, image.height_px), (32.0, 15.0));
  }
}

#[cfg(target_arch = "wasm32")]
mod platform {
  use crate::i18n::{t, tf};
  use js_sys::{Array, Promise, Uint8Array};
  use wasm_bindgen::{JsCast, JsValue};
  use wasm_bindgen_futures::JsFuture;
  use web_sys::{
    Blob, BlobPropertyBag, CanvasRenderingContext2d, HtmlCanvasElement, HtmlImageElement, Url,
  };

  struct ObjectUrl(String);
  impl Drop for ObjectUrl {
    fn drop(&mut self) {
      let _ = Url::revoke_object_url(&self.0);
    }
  }

  pub(super) async fn rasterize(
    bytes: &[u8],
    mime: &str,
    size: Option<(u32, u32)>,
  ) -> Result<(Vec<u8>, u32, u32), String> {
    rasterize_in_browser(bytes, mime, size).await.map_err(|e| {
      tf!(
        "浏览器无法转换图片：{e:?}",
        "The browser could not convert the image: {e:?}"
      )
    })
  }

  async fn rasterize_in_browser(
    bytes: &[u8],
    mime: &str,
    size: Option<(u32, u32)>,
  ) -> Result<(Vec<u8>, u32, u32), JsValue> {
    let document = web_sys::window()
      .and_then(|w| w.document())
      .ok_or(t!("缺少浏览器文档"))?;
    // Keep uploaded SVGs in the browser's isolated image decoder. Only the
    // SVGs produced by Mica's own renderers are opened as XML below.
    let external_svg = size.is_none() && (mime == "image/svg+xml" || nsh_core::svg::sniff(bytes));
    if external_svg && bytes.len() > 16 << 20 {
      return Err(t!("SVG 超过 16 MiB 解码上限").into());
    }
    let parts = if let Some((w, h)) = size {
      // Percentage-sized Mermaid roots and pt-sized RaTeX roots otherwise acquire
      // browser-dependent intrinsic dimensions. Size the SVG itself before decoding.
      let svg = std::str::from_utf8(bytes).map_err(|_| JsValue::from_str(t!("无效 SVG 编码")))?;
      let doc =
        web_sys::DomParser::new()?.parse_from_string(svg, web_sys::SupportedType::ImageSvgXml)?;
      let root = doc.document_element().ok_or(t!("缺少 SVG 根元素"))?;
      root.set_attribute("width", &w.to_string())?;
      root.set_attribute("height", &h.to_string())?;
      let xml = web_sys::XmlSerializer::new()?.serialize_to_string(&root)?;
      Array::of1(&JsValue::from_str(&xml))
    } else {
      Array::of1(&Uint8Array::from(bytes))
    };
    let options = BlobPropertyBag::new();
    options.set_type(if external_svg { "image/svg+xml" } else { mime });
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &options)?;
    let url = ObjectUrl(Url::create_object_url_with_blob(&blob)?);
    let image = HtmlImageElement::new()?;
    image.set_src(&url.0);
    JsFuture::from(image.decode()).await?;
    let (w, h) = (image.natural_width(), image.natural_height());
    if w == 0 || h == 0 {
      return Err(t!("图像解码后的尺寸为零").into());
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
      return Ok((bytes.to_vec(), w, h));
    }
    let canvas: HtmlCanvasElement = document.create_element("canvas")?.dyn_into()?;
    let scale = if external_svg {
      (super::MAX_RASTER_SIDE / f64::from(w.max(h))).min(1.0)
    } else {
      1.0
    };
    let (cw, ch) = (
      (f64::from(w) * scale).round().max(1.0) as u32,
      (f64::from(h) * scale).round().max(1.0) as u32,
    );
    canvas.set_width(cw);
    canvas.set_height(ch);
    let ctx: CanvasRenderingContext2d = canvas
      .get_context("2d")?
      .ok_or(t!("没有 Canvas 2D 上下文"))?
      .dyn_into()?;
    ctx.draw_image_with_html_image_element_and_dw_and_dh(
      &image,
      0.0,
      0.0,
      f64::from(cw),
      f64::from(ch),
    )?;
    let promise = Promise::new(&mut |resolve, reject| {
      if let Err(e) = canvas.to_blob(&resolve) {
        let _ = reject.call1(&JsValue::UNDEFINED, &e);
      }
    });
    let png: Blob = JsFuture::from(promise).await?.dyn_into()?;
    let buffer = JsFuture::from(png.array_buffer()).await?;
    Ok((Uint8Array::new(&buffer).to_vec(), w, h))
  }
}
