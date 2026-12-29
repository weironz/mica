//! Floating zoom & pan lightbox dialog for images and Mermaid diagrams.

use super::*;
use crate::i18n::{text, ui};

// ── 9. Floating Zoom & Pan Lightbox Dialog (Mermaid & Images) ────────────────

/// Compute balanced display bounds `(w, h)` for a standalone frameless image lightbox
/// inside `viewport` (`(cw, ch)`), showing small images cleanly at 1:1 without awkward
/// upscaling and shrinking large images to fit without redundant card margins.
pub(crate) fn compute_image_lightbox_fit(
  natural: Option<(f32, f32)>,
  viewport: (f32, f32),
) -> (f32, f32) {
  let avail_w = (viewport.0 - 80.0).max(160.0);
  let avail_h = (viewport.1 - 120.0).max(160.0);
  if let Some((nw, nh)) = natural
    && nw > 1.0
    && nh > 1.0
  {
    let scale = (avail_w / nw).min(avail_h / nh).min(1.0);
    return ((nw * scale).max(64.0), (nh * scale).max(48.0));
  }
  (avail_w.min(720.0), avail_h.min(480.0))
}

pub fn render_lightbox_modal(
  lightbox: Signal<Option<LightboxContent>>,
  bridge: Rc<MicaDocumentBridge>,
  image_ctx: crate::image_blocks::ImageContext,
  reading_mode: Signal<bool>,
  dark_mode: Signal<bool>,
) -> impl IntoElement {
  let zoom = signal(1.0_f32);
  let pan = signal((0.0_f32, 0.0_f32));
  let gesture: Rc<RefCell<crate::touch_selection::LightboxGesture>> =
    Rc::new(RefCell::new(crate::touch_selection::LightboxGesture::new()));
  let canvas_size = signal((1280.0_f32, 820.0_f32));
  let show_source = signal(false);
  let tap_origin: Signal<Option<(f32, f32)>> = signal(None);
  let tap_dragged = signal(false);

  when(move || lightbox.get().is_some(), {
    let br = bridge.clone();
    let img_ctx_root = image_ctx.clone();
    let gesture_root = gesture.clone();
    move || {
      let Some(content) = lightbox.get() else {
        return view().into_element();
      };
      let br_s = br.clone();
      let img_ctx = img_ctx_root.clone();
      let is_image = matches!(content, LightboxContent::Image { .. });
      let is_math = matches!(content, LightboxContent::Math { .. });
      let base_size = signal((780.0_f32, 500.0_f32));
      let apply_zoom = move |target: f32| {
        let old_z = zoom.get_untracked().max(0.01);
        let new_z = target.clamp(
          crate::touch_selection::LightboxGesture::MIN_ZOOM,
          crate::touch_selection::LightboxGesture::MAX_ZOOM,
        );
        let ratio = new_z / old_z;
        let (ox, oy) = pan.get_untracked();
        zoom.set(new_z);
        pan.set((ox * ratio, oy * ratio));
      };
      let gesture_close = gesture_root.clone();
      let gesture_reset = gesture_root.clone();
      let gesture_stage_base = gesture_root.clone();
      let close_dialog = move || {
        crate::tooltip::hide_tooltip();
        zoom.set(1.0);
        pan.set((0.0, 0.0));
        tap_origin.set(None);
        tap_dragged.set(false);
        gesture_close.borrow_mut().reset();
        show_source.set(false);
        lightbox.set(None);
      };
      // Register Escape inside the modal's reactive owner so opening the lightbox
      // always places this handler at the top of NSH's LIFO keymap stack (above
      // sidebar / editor_header / focused inputs) and cleans up automatically on close.
      let close_dialog_esc = close_dialog.clone();
      on_key_with(
        "escape",
        KeyOptions {
          when: When::Always,
          repeat: false,
          ..KeyOptions::default()
        },
        move |_| close_dialog_esc(),
      );

      // Interactive zoom/pan stage. When `frameless` (for images), keeps a completely
      // transparent backdrop and closes when tapping/clicking outside the rendered image.
      type FitResizeCallback = Rc<dyn Fn((f32, f32))>;
      let close_dialog_stage = close_dialog.clone();
      let build_zoom_pan_stage =
        move |stage_content: AnyElement,
              frameless: bool,
              on_fit_resize: Option<FitResizeCallback>| {
          let gesture_touch = gesture_stage_base.clone();
          let close_tap = close_dialog_stage.clone();
          view()
            .test_id("lightbox-pan-stage")
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .relative()
            .overflow_hidden()
            .bg(move || {
              if frameless {
                TRANSPARENT_RGBA
              } else {
                palette(dark_mode.get()).surface_sunken
              }
            })
            .cursor(Cursor::Grab)
            .on_layout(move |b: &Bounds<Points>| {
              let (w, h) = (b.size.width.0, b.size.height.0);
              if w > 10.0 && h > 10.0 {
                let (pw, ph) = canvas_size.get_untracked();
                if (pw - w).abs() > 2.0 || (ph - h).abs() > 2.0 {
                  canvas_size.set((w, h));
                  if let Some(ref cb) = on_fit_resize {
                    cb((w, h));
                  }
                }
              }
            })
            .on_wheel(move |ev: &WheelEvent| {
              let dy = match ev.delta {
                WheelDelta::Points(pt) => f32::from(pt.y),
                WheelDelta::Lines(pt) => pt.y * 24.0,
              };
              if dy.abs() > 0.01 {
                let factor = if dy < 0.0 { 1.12 } else { 1.0 / 1.12 };
                apply_zoom(zoom.get_untracked() * factor);
              }
            })
            .claim_touches(TouchClaim::on_start().block_native(true))
            .keep_touches(true)
            .on_touch({
              let last_tap_ms = Rc::new(Cell::new(0.0_f64));
              let last_tap_pos = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
              let close_swipe = close_tap.clone();
              move |e: &nsh_core::TouchEvent| {
                match e.phase {
                  nsh_core::TouchPhase::Start if e.points.len() == 1 => {
                    let p = &e.points[0];
                    tap_origin.set(Some((f32::from(p.location.x), f32::from(p.location.y))));
                    tap_dragged.set(false);
                  }
                  nsh_core::TouchPhase::Move => {
                    if e.points.len() >= 2 {
                      tap_dragged.set(true);
                    } else if let (Some((sx, sy)), Some(p)) =
                      (tap_origin.get_untracked(), e.points.first())
                    {
                      let dx = f32::from(p.location.x) - sx;
                      let dy = f32::from(p.location.y) - sy;
                      if dx * dx + dy * dy > 36.0 {
                        tap_dragged.set(true);
                      }
                    }
                  }
                  nsh_core::TouchPhase::End => {
                    if !tap_dragged.get_untracked()
                      && let Some((tx, ty)) = tap_origin.get_untracked()
                    {
                      let (cw, ch) = canvas_size.get_untracked();
                      let (bw, bh) = base_size.get_untracked();
                      let z = zoom.get_untracked();
                      let (ox, oy) = pan.get_untracked();
                      let img_l = (cw - bw * z) * 0.5 + ox;
                      let img_t = (ch - bh * z) * 0.5 + oy;
                      let inside =
                        tx >= img_l && tx <= img_l + bw * z && ty >= img_t && ty <= img_t + bh * z;
                      tap_origin.set(None);
                      if frameless && !inside {
                        close_tap();
                        return;
                      }
                      if inside {
                        let now = crate::touch_selection::now_ms();
                        let prev = last_tap_ms.replace(now);
                        let (px0, py0) = last_tap_pos.replace((tx, ty));
                        let near = (tx - px0).hypot(ty - py0) <= 36.0;
                        if prev > 0.0 && (now - prev) <= 320.0 && near {
                          last_tap_ms.set(0.0);
                          let (nz, np) = crate::touch_selection::toggle_lightbox_double_tap_zoom(
                            z,
                            (cw, ch),
                            (tx, ty),
                          );
                          let clamped =
                            crate::touch_selection::clamp_lightbox_pan(np, (cw, ch), (bw, bh), nz);
                          zoom.set(nz);
                          pan.set(clamped);
                          return;
                        }
                      }
                    } else if tap_dragged.get_untracked()
                      && let (Some((sx, sy)), Some(p)) =
                        (tap_origin.get_untracked(), e.points.first())
                    {
                      let dx = f32::from(p.location.x) - sx;
                      let dy = f32::from(p.location.y) - sy;
                      tap_origin.set(None);
                      if crate::touch_selection::should_swipe_down_dismiss_lightbox(
                        zoom.get_untracked(),
                        dx,
                        dy,
                      ) {
                        close_swipe();
                        return;
                      }
                    }
                  }
                  nsh_core::TouchPhase::Cancel => {
                    tap_origin.set(None);
                  }
                  _ => {}
                }

                let pts: Vec<crate::touch_selection::LightboxTouchPt> = e
                  .points
                  .iter()
                  .map(|p| crate::touch_selection::LightboxTouchPt {
                    id: p.id,
                    page: (f32::from(p.page.x), f32::from(p.page.y)),
                    location: (f32::from(p.location.x), f32::from(p.location.y)),
                    changed: p.changed,
                  })
                  .collect();
                let cs = canvas_size.get_untracked();
                let bs = base_size.get_untracked();
                if let Some((next_zoom, next_pan)) = gesture_touch.borrow_mut().handle_touch(
                  e.phase,
                  &pts,
                  cs,
                  zoom.get_untracked(),
                  pan.get_untracked(),
                ) {
                  let clamped =
                    crate::touch_selection::clamp_lightbox_pan(next_pan, cs, bs, next_zoom);
                  if (next_zoom - zoom.get_untracked()).abs() > 1e-4 {
                    zoom.set(next_zoom);
                  }
                  pan.set(clamped);
                }
              }
            })
            .child(
              view()
                .absolute()
                .left(move || {
                  let (cw, _) = canvas_size.get();
                  let (ox, _) = pan.get();
                  let (bw, _) = base_size.get();
                  px((cw - bw * zoom.get()) * 0.5 + ox)
                })
                .top(move || {
                  let (_, ch) = canvas_size.get();
                  let (_, oy) = pan.get();
                  let (_, bh) = base_size.get();
                  px((ch - bh * zoom.get()) * 0.5 + oy)
                })
                .pointer_events(PointerEvents::None)
                .child(stage_content),
            )
            .child(when(
              move || !frameless,
              move || {
                view()
                  .absolute()
                  .left(px(12.0))
                  .bottom(px(10.0))
                  .px_2()
                  .py_1()
                  .rounded(px(6.0))
                  .bg(move || palette(dark_mode.get()).surface_overlay)
                  .border_1()
                  .border_color(move || palette(dark_mode.get()).border_subtle)
                  .pointer_events(PointerEvents::None)
                  .child(
                    text("双指捏合 / 滚轮缩放 · 拖拽平移")
                      .text_size(px(11.5))
                      .text_color(move || palette(dark_mode.get()).text_faint),
                  )
              },
            ))
        };

      let modal_content = match content {
        LightboxContent::Image {
          url,
          alt,
          natural_size,
          block_id,
          resolved,
        } => {
          let raw_natural = signal(natural_size);
          let copied_flash = signal(false);
          let copied_gen = signal(0u64);
          let fit_now = compute_image_lightbox_fit(natural_size, canvas_size.get_untracked());
          base_size.set(fit_now);
          let on_fit_resize: Rc<dyn Fn((f32, f32))> = Rc::new(move |vp| {
            base_size.set(compute_image_lightbox_fit(raw_natural.get_untracked(), vp));
          });
          let img_el = image(ImageSrc::from(url))
            .w(move || px(base_size.get().0 * zoom.get()))
            .h(move || px(base_size.get().1 * zoom.get()))
            .rounded(px(4.0))
            .shadow_md()
            .on_load(
              move |sz: &nsh_core::geometry::Size<nsh_core::geometry::DevicePixels>| {
                let nw = sz.width.0 as f32;
                let nh = sz.height.0 as f32;
                if nw > 1.0 && nh > 1.0 {
                  raw_natural.set(Some((nw, nh)));
                  base_size.set(compute_image_lightbox_fit(
                    Some((nw, nh)),
                    canvas_size.get_untracked(),
                  ));
                }
              },
            )
            .into_element();

          let reset_fn = gesture_reset.clone();
          let close_btn_fn = close_dialog.clone();
          let close_after_del = close_dialog.clone();
          let alt_cap = alt.clone();
          let has_alt = !alt.trim().is_empty();

          let mut dock = view()
            .test_id("lightbox-bottom-bar")
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .bg(rgba(0x1E20_24D8))
            .border_1()
            .border_color(rgba(0xFFFF_FF24))
            .shadow_md()
            .child(
              button()
                .test_id("lightbox-zoom-out")
                .accessibility_label(ui("缩小"))
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(8.0))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgba(0xFFFF_FF22)))
                .on_press(move || apply_zoom(zoom.get_untracked() / 1.25))
                .child(text("−").text_size(px(13.0)).text_color(rgba(0xF4F4_F5FF))),
            )
            .child(
              text(move || format!("{}%", (zoom.get() * 100.0).round() as i32))
                .px_2()
                .text_size(px(12.0))
                .text_color(rgba(0xE4E4_E7FF)),
            )
            .child(
              button()
                .test_id("lightbox-zoom-in")
                .accessibility_label(ui("放大"))
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(8.0))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgba(0xFFFF_FF22)))
                .on_press(move || apply_zoom(zoom.get_untracked() * 1.25))
                .child(text("+").text_size(px(13.0)).text_color(rgba(0xF4F4_F5FF))),
            )
            .child(
              button()
                .test_id("lightbox-zoom-reset")
                .px_2()
                .h(px(28.0))
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .hover(|s| s.bg(rgba(0xFFFF_FF22)))
                .on_press(move || {
                  zoom.set(1.0);
                  pan.set((0.0, 0.0));
                  reset_fn.borrow_mut().reset();
                })
                .child(
                  text("重置")
                    .text_size(px(11.5))
                    .text_color(rgba(0xF4F4_F5FF)),
                ),
            );

          if let Some(res) = resolved {
            let res = *res;
            let res_dl = res.clone();
            let ctx_dl = img_ctx.clone();
            let res_cp = res;
            let ctx_cp = img_ctx.clone();
            dock = dock
              .child(view().w(px(1.0)).h(px(16.0)).mx_1().bg(rgba(0xFFFF_FF28)))
              .child(crate::tooltip::with_tooltip(
                button()
                  .test_id("lightbox-download-btn")
                  .accessibility_label(ui("下载图片"))
                  .w(px(30.0))
                  .h(px(28.0))
                  .rounded(px(8.0))
                  .items_center()
                  .justify_center()
                  .hover(|s| s.bg(rgba(0xFFFF_FF22)))
                  .on_press(move || {
                    crate::tooltip::hide_tooltip();
                    crate::image_blocks::download_image_block(res_dl.clone(), ctx_dl.clone());
                  })
                  .child(mica_icons::download_icon("#F4F4F5")),
                "下载图片",
              ))
              .child(crate::tooltip::with_tooltip(
                button()
                  .test_id("lightbox-copy-btn")
                  .accessibility_label(ui("复制图片"))
                  .w(px(30.0))
                  .h(px(28.0))
                  .rounded(px(8.0))
                  .items_center()
                  .justify_center()
                  .hover(|s| s.bg(rgba(0xFFFF_FF22)))
                  .on_press(move || {
                    crate::tooltip::hide_tooltip();
                    crate::image_blocks::copy_image_from_user_action(
                      res_cp.clone(),
                      ctx_cp.clone(),
                    );
                    let next_gen = copied_gen.get_untracked().wrapping_add(1);
                    copied_gen.set(next_gen);
                    copied_flash.set(true);
                    drop(nsh_core::element::set_timeout(
                      std::time::Duration::from_millis(1400),
                      move || {
                        if copied_gen.get_untracked() == next_gen {
                          copied_flash.set(false);
                        }
                      },
                    ));
                  })
                  .child(dynamic(move || {
                    if copied_flash.get() {
                      mica_icons::check_sm("#4ADE80")
                    } else {
                      mica_icons::copy_icon("#F4F4F5")
                    }
                  })),
                "复制图片",
              ));
          }

          if let Some(bid) = block_id {
            let br_del = br_s.clone();
            dock = dock.child(when(move || !reading_mode.get(), {
              let bid_c = bid.clone();
              let br_c = br_del.clone();
              let close_c = close_after_del.clone();
              move || {
                let bid_d = bid_c.clone();
                let br_d = br_c.clone();
                let close_d = close_c.clone();
                view()
                  .flex_row()
                  .items_center()
                  .gap_1()
                  .child(view().w(px(1.0)).h(px(16.0)).mx_1().bg(rgba(0xFFFF_FF28)))
                  .child(crate::tooltip::with_tooltip(
                    button()
                      .test_id("lightbox-delete-btn")
                      .accessibility_label(ui("删除图片"))
                      .w(px(30.0))
                      .h(px(28.0))
                      .rounded(px(8.0))
                      .items_center()
                      .justify_center()
                      .hover(|s| s.bg(rgba(0xEF44_4433)))
                      .on_press(move || {
                        crate::tooltip::hide_tooltip();
                        if let Some(idx) =
                          crate::image_blocks::find_block_index_by_id(&br_d, &bid_d)
                        {
                          br_d.delete_block_at(idx);
                        }
                        close_d();
                      })
                      .child(mica_icons::trash_icon("#F87171")),
                    "删除图片",
                  ))
              }
            }));
          }

          view()
            .test_id("mica-lightbox-modal")
            .absolute()
            .inset_0()
            .z_index(66)
            .child(build_zoom_pan_stage(img_el, true, Some(on_fit_resize)))
            .child(
              view()
                .absolute()
                .top(px(16.0))
                .right(px(16.0))
                .z_index(68)
                .child(crate::tooltip::with_tooltip(
                  button()
                    .test_id("lightbox-close-btn")
                    .accessibility_label(ui("关闭预览"))
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded(px(18.0))
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x1E20_24CC))
                    .border_1()
                    .border_color(rgba(0xFFFF_FF28))
                    .shadow_sm()
                    .hover(|s| s.bg(rgba(0x3235_3CE6)))
                    .on_press(close_btn_fn)
                    .child(mica_icons::close_icon("#F4F4F5")),
                  "关闭 (Esc)",
                )),
            )
            .child(
              view()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(20.0))
                .z_index(68)
                .items_center()
                .gap(px(8.0))
                .pointer_events(PointerEvents::BoxNone)
                .child(when(move || has_alt, {
                  let a = alt_cap.clone();
                  move || {
                    view()
                      .px_3()
                      .py_1()
                      .rounded(px(6.0))
                      .bg(rgba(0x1E20_24BF))
                      .border_1()
                      .border_color(rgba(0xFFFF_FF1E))
                      .child(
                        text(a.clone())
                          .text_size(px(12.5))
                          .text_color(rgba(0xF4F4_F5FF)),
                      )
                  }
                }))
                .child(dock),
            )
            .into_element()
        }
        LightboxContent::Mermaid {
          block_index,
          source,
        }
        | LightboxContent::Math {
          block_index,
          source,
        } => {
          use crate::block_atomic_views::{GraphicKind, fit_graphic};
          let kind = if is_math {
            GraphicKind::Math
          } else {
            GraphicKind::Mermaid
          };
          let live_source = signal(source);
          let diagram_el = dynamic(move || {
            let _ = crate::preview_render::preview_rev().get();
            let current_src = live_source.get();
            if let Some((markup, natural)) = kind.render(&current_src, dark_mode.get()) {
              let (w, h) = canvas_size.get();
              let fitted = fit_graphic(natural, (w - 16.0, h - 16.0));
              if base_size.get_untracked() != fitted {
                base_size.set(fitted);
              }
              kind.image(&markup, "lightbox-graphic-image", move || {
                let z = zoom.get();
                (fitted.0 * z, fitted.1 * z)
              })
            } else {
              text(current_src)
                .text_size(px(13.0))
                .text_color(move || palette(dark_mode.get()).text_primary)
                .into_element()
            }
          })
          .into_element();

          let close_btn_fn = close_dialog.clone();
          view()
            .test_id("mica-lightbox-modal")
            .w(relative(0.96))
            .max_w(px(1080.0))
            .h(relative(0.82))
            .max_h(px(740.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(move || palette(dark_mode.get()).border_normal)
            .bg(move || palette(dark_mode.get()).surface_overlay)
            .overflow_hidden()
            .shadow_md()
            .z_index(66)
            .child(
              view()
                .w_full()
                .min_h(px(46.0))
                .flex_shrink_0()
                .px_2()
                .py_1()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(move || palette(dark_mode.get()).border_subtle)
                .child(
                  text(if is_math {
                    "公式预览"
                  } else {
                    "Mermaid 图表预览"
                  })
                  .text_size(px(14.0))
                  .font_weight(FontWeight::SEMIBOLD)
                  .text_color(move || palette(dark_mode.get()).text_primary),
                )
                .child(
                  view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .flex_wrap()
                    .child(
                      button()
                        .test_id("lightbox-zoom-out")
                        .accessibility_label(ui("缩小"))
                        .min_h(px(32.0))
                        .justify_center()
                        .px_2()
                        .py_1()
                        .rounded(px(4.0))
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .on_press(move || apply_zoom(zoom.get_untracked() / 1.25))
                        .child(
                          text("−")
                            .text_size(px(12.0))
                            .text_color(move || palette(dark_mode.get()).text_primary),
                        ),
                    )
                    .child(
                      text(move || format!("{}%", (zoom.get() * 100.0).round() as i32))
                        .text_size(px(12.5))
                        .text_color(move || palette(dark_mode.get()).text_muted),
                    )
                    .child(
                      button()
                        .test_id("lightbox-zoom-in")
                        .accessibility_label(ui("放大"))
                        .min_h(px(32.0))
                        .justify_center()
                        .px_2()
                        .py_1()
                        .rounded(px(4.0))
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .on_press(move || apply_zoom(zoom.get_untracked() * 1.25))
                        .child(
                          text("+")
                            .text_size(px(12.0))
                            .text_color(move || palette(dark_mode.get()).text_primary),
                        ),
                    )
                    .child(
                      button()
                        .test_id("lightbox-zoom-reset")
                        .accessibility_label(ui("恢复适配"))
                        .min_h(px(32.0))
                        .justify_center()
                        .px_2()
                        .py_1()
                        .rounded(px(4.0))
                        .hover(move |s| s.bg(palette(dark_mode.get_untracked()).surface_hover))
                        .on_press(move || {
                          zoom.set(1.0);
                          pan.set((0.0, 0.0));
                          gesture_reset.borrow_mut().reset();
                        })
                        .child(
                          text("重置")
                            .text_size(px(11.5))
                            .text_color(move || palette(dark_mode.get()).text_primary),
                        ),
                    )
                    .child(mini_chip("源码", dark_mode, move || {
                      show_source.set(!show_source.get_untracked());
                    }))
                    .child(
                      button()
                        .test_id("lightbox-close-btn")
                        .accessibility_label(ui("关闭预览"))
                        .min_h(px(32.0))
                        .justify_center()
                        .px_3()
                        .py_1()
                        .rounded(px(6.0))
                        .bg(move || palette(dark_mode.get()).accent)
                        .on_press(close_btn_fn)
                        .child(
                          text("关闭")
                            .text_size(px(12.5))
                            .text_color(nsh_core::color::white()),
                        ),
                    ),
                ),
            )
            .child(
              view()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .child(build_zoom_pan_stage(diagram_el, false, None))
                .child(when(
                  move || show_source.get(),
                  move || {
                    let br_e = br_s.clone();
                    let se = live_source.get_untracked();
                    view()
                      .w_full()
                      .h(px(200.0))
                      .flex_shrink_0()
                      .p_3()
                      .border_t_1()
                      .border_color(move || palette(dark_mode.get()).border_normal)
                      .bg(move || palette(dark_mode.get()).code_bg)
                      .child(
                        input()
                          .w_full()
                          .h_full()
                          .multiline(true)
                          .default_value(se)
                          .text_size(px(13.5))
                          .line_height(px(21.0))
                          .font_family(crate::mica_theme::CODE_MONO_FONT_FAMILY)
                          .text_color(move || palette(dark_mode.get()).text_primary)
                          .bg(move || palette(dark_mode.get()).code_bg)
                          .border(px(0.0))
                          .on_change(move |v: &str| {
                            br_e.update_block_source_at(block_index, v);
                            live_source.set(v.to_string());
                          }),
                      )
                  },
                )),
            )
            .into_element()
        }
      };

      view()
        .test_id("mica-lightbox-backdrop")
        .absolute()
        .inset_0()
        .z_index(65)
        .items_center()
        .justify_center()
        .bg(move || {
          if is_image {
            rgba(0x0000_00D9)
          } else {
            palette(dark_mode.get()).backdrop
          }
        })
        .child(
          button()
            .test_id("lightbox-backdrop-dismiss")
            .accessibility_label(ui("关闭预览弹窗"))
            .absolute()
            .inset_0()
            .on_press(close_dialog),
        )
        .child(modal_content)
        .into_element()
    }
  })
}
