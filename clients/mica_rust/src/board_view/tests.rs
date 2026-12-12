use super::*;

#[test]
fn merge_session_with_remote_applies_three_way_merge() {
  let base = BoardSnapshot::template_whiteboard();
  let base_json = base.to_compact_json();
  let mut session = BoardSession::new(base.clone());
  let n0_id = base.nodes[0].id.clone();
  session.dispatch(BoardCommand::SetNodeText {
    node_id: n0_id.clone(),
    text: "本地修改标题".into(),
    measured_height: None,
  });
  let mut remote = base.clone();
  remote.nodes[0].x = 420.0;
  assert!(merge_session_with_remote(
    &mut session,
    &base_json,
    &remote.to_compact_json()
  ));
  let n0 = session.node_by_id(&n0_id).unwrap();
  assert_eq!(n0.text, "本地修改标题");
  assert!((n0.x - 420.0).abs() < 1e-6);
}

#[test]
fn sanitize_filename_strips_illegal_path_chars() {
  assert_eq!(sanitize_filename("架构/设计:v1?"), "架构_设计_v1_");
  assert_eq!(sanitize_filename("   "), "未命名画板");
}

#[test]
fn board_swatches_and_catalog_match_feishu_parity() {
  assert_eq!(FILL_SWATCHES.len(), 8);
  assert_eq!(STROKE_SWATCHES.len(), 6);
  assert_eq!(BOARD_SHAPES.len(), 12);
  assert_eq!(BOARD_TECH_ICONS.len(), 20);
  for icon in BOARD_TECH_ICONS {
    assert!(
      tech_icon_svg_inner(icon.id).is_some(),
      "missing svg for {}",
      icon.id
    );
  }
}

#[test]
fn paint_board_renders_all_node_kinds_and_overlays_without_panicking() {
  let mut session = BoardSession::new(BoardSnapshot::template_flowchart());
  session.dispatch(BoardCommand::AddNode {
    world_x: 100.0,
    world_y: 100.0,
    kind: "icon_card".into(),
    icon: Some("database".into()),
    text: Some("Postgres".into()),
    width: None,
    height: None,
    fill: Some("#F5F0FF".into()),
    stroke: Some("#8250DF".into()),
    start_editing: false,
  });
  session.dispatch(BoardCommand::AddNode {
    world_x: 200.0,
    world_y: 200.0,
    kind: "frame".into(),
    icon: None,
    text: Some("分组".into()),
    width: None,
    height: None,
    fill: None,
    stroke: None,
    start_editing: false,
  });
  let mut mind_session = BoardSession::new(BoardSnapshot::template_mindmap());
  let root_id = mind_session.snapshot().nodes[0].id.clone();
  mind_session.dispatch(BoardCommand::SelectNode {
    id: root_id.clone(),
    additive: false,
  });
  let _ = paint_board(&session, false, (1280.0, 800.0));
  let _ = paint_board(&session, true, (1280.0, 800.0));
  let _ = paint_board(&mind_session, false, (1280.0, 800.0));
  mind_session.dispatch(BoardCommand::ToggleCollapse { node_id: root_id });
  let _ = paint_board(&mind_session, true, (1280.0, 800.0));
}

#[test]
fn paint_board_uses_batched_dot_grid_and_no_gpu_shadow_blur() {
  use nsh_core::canvas::CanvasOp;
  let mut s = BoardSession::from_json(&mica_board::starter_board_json("whiteboard"));
  s.dispatch(BoardCommand::FitToContent {
    viewport: Some([1920.0, 1080.0]),
  });
  let drawing = paint_board(&s, false, (1920.0, 1080.0)).finish();
  assert!(
    drawing.ops.len() < 300,
    "1920x1080 dot grid + starter board must stay compact (got {} ops; old FillRect loop emitted 1600..4800)",
    drawing.ops.len()
  );
  assert!(
    !drawing
      .ops
      .iter()
      .any(|op| matches!(op, CanvasOp::ShadowBlur(_))),
    "paint_board must not emit Direct2D GPU ShadowBlur effect ops per frame"
  );
}

#[test]
fn hover_and_drag_emit_zero_inspector_churn_and_recover_stale_gestures() {
  use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, MouseButton, MouseEvent,
    PressEvent, ViewKind,
    element::{NoEvent, Root, Scope},
    geometry::{point, px, size},
    keymap::Modifiers,
  };

  struct BoardHarness;
  thread_local! {
    static TEST_SESS: RefCell<Option<Rc<RefCell<BoardSession>>>> = const { RefCell::new(None) };
  }
  impl nsh_core::element::Component for BoardHarness {
    type Props = ();
    type Event = NoEvent;
    fn view(_: Self::Props, _: Scope<Self::Event>) -> impl IntoElement {
      let json = mica_board::starter_board_json("whiteboard");
      let sess = Rc::new(RefCell::new(BoardSession::from_json(&json)));
      let rev = signal(0u64);
      let dm = signal(false);
      TEST_SESS.with(|s| *s.borrow_mut() = Some(sess.clone()));
      board_view_with_rev_and_close(sess, rev, dm, Rc::new(|_| {}), None)
    }
  }

  let mut core = Core::new(ApproxTextEngine, size(px(1280.0), px(820.0)));
  core.mount_root(&Root::of::<BoardHarness>());
  let batch0 = core.commit().unwrap();
  let canvas_id = batch0
    .items
    .iter()
    .find_map(|item| match item {
      MountItem::Create {
        id,
        kind: ViewKind::Canvas,
        ..
      } => Some(*id),
      _ => None,
    })
    .expect("board-canvas node id");
  core.component_event(
    canvas_id,
    EventKind::Layout,
    &EventPayload::Layout(Bounds::new(
      point(px(0.0), px(50.0)),
      size(px(1280.0), px(770.0)),
    )),
  );
  let _ = core.commit();

  let sess = TEST_SESS.with(|s| s.borrow().clone().unwrap());
  let (n0_screen, n0_bottom_port, n1_screen) = {
    let s = sess.borrow();
    let n0 = &s.snapshot().nodes[0];
    let n1 = &s.snapshot().nodes[1];
    let p0 = s.world_to_screen([n0.x + n0.w * 0.5, n0.y + n0.h * 0.5]);
    let pb = s.world_to_screen([n0.x + n0.w * 0.5, n0.y + n0.h]);
    let p1 = s.world_to_screen([n1.x + n1.w * 0.5, n1.y + n1.h * 0.5]);
    (
      (p0[0] as f32, p0[1] as f32),
      (pb[0] as f32, pb[1] as f32),
      (p1[0] as f32, p1[1] as f32),
    )
  };

  // 1. Click node 0, then drag connector from bottom port to node 1 (selects new edge).
  core.component_event(
    canvas_id,
    EventKind::PressDown,
    &EventPayload::Press(PressEvent {
      position: point(px(n0_screen.0), px(n0_screen.1)),
      page_position: point(px(n0_screen.0), px(n0_screen.1 + 50.0)),
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  let _ = core.commit();
  core.component_event(
    canvas_id,
    EventKind::MouseUp,
    &EventPayload::Mouse(MouseEvent::released(
      point(px(n0_screen.0), px(n0_screen.1)),
      point(px(n0_screen.0), px(n0_screen.1 + 50.0)),
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  let _ = core.commit();

  core.component_event(
    canvas_id,
    EventKind::PressDown,
    &EventPayload::Press(PressEvent {
      position: point(px(n0_bottom_port.0), px(n0_bottom_port.1)),
      page_position: point(px(n0_bottom_port.0), px(n0_bottom_port.1 + 50.0)),
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  let _ = core.commit();
  for step in 1..=8 {
    let t = step as f32 / 8.0;
    let x = n0_bottom_port.0 + (n1_screen.0 - n0_bottom_port.0) * t;
    let y = n0_bottom_port.1 + (n1_screen.1 - n0_bottom_port.1) * t;
    core.component_event(
      canvas_id,
      EventKind::MouseMove,
      &EventPayload::Mouse(MouseEvent::new(
        point(px(x), px(y)),
        point(px(x), px(y + 50.0)),
        Modifiers::default(),
        Some(MouseButton::Left),
      )),
    );
    if let Some(b) = core.commit() {
      let creates = b
        .items
        .iter()
        .filter(|i| matches!(i, MountItem::Create { .. }))
        .count();
      assert_eq!(
        creates, 0,
        "PointerMove during connector drag must never rebuild UI chrome/inspector"
      );
    }
  }
  core.component_event(
    canvas_id,
    EventKind::MouseUp,
    &EventPayload::Mouse(MouseEvent::released(
      point(px(n1_screen.0), px(n1_screen.1)),
      point(px(n1_screen.0), px(n1_screen.1 + 50.0)),
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  let _ = core.commit();
  assert!(
    sess.borrow().selected_edge_id().is_some(),
    "connector drag must select created edge"
  );

  // 2. Repeatedly hover over and away from node 0 while edge inspector is open:
  //    must emit ZERO UI node creates/deletes (canvas repaint only).
  for round in 0..6 {
    let (hx, hy) = if round % 2 == 0 {
      n0_screen
    } else {
      (5.0, 5.0)
    };
    core.component_event(
      canvas_id,
      EventKind::MouseMove,
      &EventPayload::Mouse(MouseEvent::new(
        point(px(hx), px(hy)),
        point(px(hx), px(hy + 50.0)),
        Modifiers::default(),
        None,
      )),
    );
    let b = core.commit().expect("hover change repaints canvas");
    let creates = b
      .items
      .iter()
      .filter(|i| matches!(i, MountItem::Create { .. }))
      .count();
    let deletes = b
      .items
      .iter()
      .filter(|i| matches!(i, MountItem::Delete { .. }))
      .count();
    assert_eq!(
      creates, 0,
      "hover round {round} must not recreate inspector/dock views"
    );
    assert_eq!(
      deletes, 0,
      "hover round {round} must not delete inspector/dock views"
    );
  }

  // 3. Stale gesture auto-recovery: start drag on node 1 (avoids double-tap on node 0),
  //    miss MouseUp (released outside canvas), next MouseMove with no pressed button
  //    must finish gesture cleanly back to Idle.
  core.component_event(
    canvas_id,
    EventKind::PressDown,
    &EventPayload::Press(PressEvent {
      position: point(px(n1_screen.0), px(n1_screen.1)),
      page_position: point(px(n1_screen.0), px(n1_screen.1 + 50.0)),
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  let _ = core.commit();
  assert!(matches!(sess.borrow().gesture(), GestureState::Drag(_)));

  core.component_event(
    canvas_id,
    EventKind::MouseMove,
    &EventPayload::Mouse(MouseEvent::new(
      point(px(n1_screen.0 + 10.0), px(n1_screen.1 + 10.0)),
      point(px(n1_screen.0 + 10.0), px(n1_screen.1 + 60.0)),
      Modifiers::default(),
      None,
    )),
  );
  let _ = core.commit();
  assert!(
    matches!(sess.borrow().gesture(), GestureState::Idle),
    "MouseMove with no pressed button must recover stale Drag gesture back to Idle"
  );
}

#[test]
fn embedded_board_modal_survives_first_drag_persist_and_allows_subsequent_drags() {
  use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, MouseButton, MouseEvent,
    PressEvent, ViewKind,
    element::{NoEvent, Root, Scope},
    geometry::{point, px, size},
    keymap::Modifiers,
  };

  thread_local! {
    static EMB_SESS: RefCell<Option<Rc<RefCell<BoardSession>>>> = const { RefCell::new(None) };
    static CARD_REBUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static PERSIST_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
  }
  CARD_REBUILDS.with(|c| c.set(0));
  PERSIST_COUNT.with(|c| c.set(0));

  struct EmbeddedModalHost;
  impl nsh_core::element::Component for EmbeddedModalHost {
    type Props = ();
    type Event = NoEvent;
    fn view(_: (), _: Scope<Self::Event>) -> impl IntoElement {
      let initial_md = format!(
        "```mica-board\n{}\n```",
        mica_board::starter_board_json("whiteboard")
      );
      let bridge = crate::editor_bridge::MicaDocumentBridge::from_markdown(&initial_md);
      let block_id = bridge.block_at(0).expect("embedded board block").id;
      let embedded_board_edit: Signal<Option<crate::app_chrome::EmbeddedBoardEdit>> = signal(None);
      let dark_mode = signal(false);
      let br_card = bridge.clone();
      let br_modal = bridge;
      let bid_card = block_id.clone();
      let bid_modal = block_id;
      view()
        .w_full()
        .h_full()
        // Mirrors a virtual-list block card whose reactive owner is disposed whenever
        // `update_block_source_at` bumps the block's revision signal.
        .child(dynamic(move || {
          let _ = br_card.block_rev_signal(&bid_card).get();
          CARD_REBUILDS.with(|c| c.set(c.get() + 1));
          let br_open = br_card.clone();
          button()
            .test_id("open-embedded-card")
            .on_press(move || {
              let src = br_open.block_at(0).expect("board block").text;
              let sess = Rc::new(RefCell::new(BoardSession::from_json(&src)));
              EMB_SESS.with(|s| *s.borrow_mut() = Some(sess.clone()));
              embedded_board_edit.set(Some(crate::app_chrome::EmbeddedBoardEdit {
                block_pos: 0,
                base_json: src,
                session: sess,
              }));
            })
            .child(text("编辑画板"))
            .into_element()
        }))
        .child(when(
          move || embedded_board_edit.get().is_some(),
          move || {
            let br = br_modal.clone();
            // Count persists by watching block 0 rev updates from the modal.
            let rev_sig = br.block_rev_signal(&bid_modal);
            effect(move || {
              let _ = rev_sig.get();
              PERSIST_COUNT.with(|c| c.set(c.get() + 1));
            });
            crate::app_chrome::render_embedded_board_modal(embedded_board_edit, br, dark_mode)
          },
        ))
    }
  }

  let mut core = Core::new(ApproxTextEngine, size(px(1280.0), px(820.0)));
  core.mount_root(&Root::of::<EmbeddedModalHost>());
  let batch0 = core.commit().unwrap();
  let open_btn_id = batch0
    .items
    .iter()
    .find_map(|item| match item {
      MountItem::ViewProps { id, props }
        if props.test_id.as_deref() == Some("open-embedded-card") =>
      {
        Some(*id)
      }
      _ => None,
    })
    .expect("open-embedded-card button");

  // 1. Open embedded board modal from inside the transient block card's on_press owner.
  core.component_event(open_btn_id, EventKind::Press, &EventPayload::None);
  let batch_open = core.commit().unwrap();
  let canvas_id = batch_open
    .items
    .iter()
    .find_map(|item| match item {
      MountItem::Create {
        id,
        kind: ViewKind::Canvas,
        ..
      } => Some(*id),
      _ => None,
    })
    .expect("embedded modal board-canvas");
  core.component_event(
    canvas_id,
    EventKind::Layout,
    &EventPayload::Layout(Bounds::new(
      point(px(0.0), px(84.0)),
      size(px(1280.0), px(736.0)),
    )),
  );
  let _ = core.commit();

  let sess = EMB_SESS.with(|s| s.borrow().clone().unwrap());
  let screen_center = |idx: usize| -> (f32, f32) {
    let s = sess.borrow();
    let n = &s.snapshot().nodes[idx];
    let p = s.world_to_screen([n.x + n.w * 0.5, n.y + n.h * 0.5]);
    (p[0] as f32, p[1] as f32)
  };

  // 2. Drag node 0 -> MouseUp persists into bridge -> block card behind modal re-renders
  //    and disposes the old card owner.
  let p0 = screen_center(0);
  let n0_before = {
    let s = sess.borrow();
    (s.snapshot().nodes[0].x, s.snapshot().nodes[0].y)
  };
  let rebuilds_before = CARD_REBUILDS.with(|c| c.get());
  core.component_event(
    canvas_id,
    EventKind::PressDown,
    &EventPayload::Press(PressEvent {
      position: point(px(p0.0), px(p0.1)),
      page_position: point(px(p0.0), px(p0.1 + 84.0)),
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  let _ = core.commit();
  std::thread::sleep(std::time::Duration::from_millis(12));
  core.component_event(
    canvas_id,
    EventKind::MouseMove,
    &EventPayload::Mouse(MouseEvent::new(
      point(px(p0.0 + 40.0), px(p0.1 + 60.0)),
      point(px(p0.0 + 40.0), px(p0.1 + 144.0)),
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  let _ = core.commit();
  core.component_event(
    canvas_id,
    EventKind::MouseUp,
    &EventPayload::Mouse(MouseEvent::released(
      point(px(p0.0 + 40.0), px(p0.1 + 60.0)),
      point(px(p0.0 + 40.0), px(p0.1 + 144.0)),
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  let _ = core.commit();
  assert!(
    CARD_REBUILDS.with(|c| c.get()) > rebuilds_before,
    "persisting first drag must re-render the underlying block card (disposing its previous owner)"
  );

  // 3. Drag node 1 afterwards: modal canvas rev must remain live, repainting and persisting
  //    without panicking on a disposed owner.
  let p1 = screen_center(1);
  let n1_before = {
    let s = sess.borrow();
    (s.snapshot().nodes[1].x, s.snapshot().nodes[1].y)
  };
  let rebuilds_after_drag0 = CARD_REBUILDS.with(|c| c.get());
  core.component_event(
    canvas_id,
    EventKind::PressDown,
    &EventPayload::Press(PressEvent {
      position: point(px(p1.0), px(p1.1)),
      page_position: point(px(p1.0), px(p1.1 + 84.0)),
      modifiers: Modifiers::default(),
      clicks: 1,
    }),
  );
  let b_down1 = core
    .commit()
    .expect("second drag press must repaint canvas");
  assert!(
    b_down1
      .items
      .iter()
      .any(|i| matches!(i, MountItem::Canvas { id, .. } if *id == canvas_id)),
    "canvas must still repaint on second node press after card owner disposal"
  );
  std::thread::sleep(std::time::Duration::from_millis(12));
  core.component_event(
    canvas_id,
    EventKind::MouseMove,
    &EventPayload::Mouse(MouseEvent::new(
      point(px(p1.0 + 50.0), px(p1.1 + 70.0)),
      point(px(p1.0 + 50.0), px(p1.1 + 154.0)),
      Modifiers::default(),
      Some(MouseButton::Left),
    )),
  );
  let b_move1 = core.commit().expect("second drag move must repaint canvas");
  assert!(
    b_move1
      .items
      .iter()
      .any(|i| matches!(i, MountItem::Canvas { id, .. } if *id == canvas_id)),
    "canvas must repaint during second node drag"
  );
  core.component_event(
    canvas_id,
    EventKind::MouseUp,
    &EventPayload::Mouse(MouseEvent::released(
      point(px(p1.0 + 50.0), px(p1.1 + 70.0)),
      point(px(p1.0 + 50.0), px(p1.1 + 154.0)),
      Modifiers::default(),
      MouseButton::Left,
    )),
  );
  let _ = core.commit();

  let (n0_after, n1_after) = {
    let s = sess.borrow();
    (
      (s.snapshot().nodes[0].x, s.snapshot().nodes[0].y),
      (s.snapshot().nodes[1].x, s.snapshot().nodes[1].y),
    )
  };
  assert!(
    (n0_after.0 - n0_before.0).abs() > 10.0,
    "first node must move: {n0_before:?} -> {n0_after:?}"
  );
  assert!(
    (n1_after.0 - n1_before.0).abs() > 10.0,
    "second node must move after first drag persisted: {n1_before:?} -> {n1_after:?}"
  );
  assert!(
    CARD_REBUILDS.with(|c| c.get()) > rebuilds_after_drag0,
    "second drag must also persist back to the document block"
  );
}

#[test]
fn inline_edit_hides_canvas_text_and_centers_directly_over_node() {
  use nsh_core::canvas::CanvasOp;

  let mut s = BoardSession::new(BoardSnapshot::template_mindmap());
  let root = s.snapshot().nodes[0].clone();
  let zoom = 1.25f32;
  let pan = [120.0f64, 90.0f64];
  s.set_viewport(zoom as f64, pan);

  let (left, top, width, height, fs, _fg) = inline_edit_metrics(&root, zoom, pan, false);
  let expected_cx = (root.x + root.w * 0.5) as f32 * zoom + pan[0] as f32;
  let expected_cy = (root.y + root.h * 0.5) as f32 * zoom + pan[1] as f32;
  assert!(
    ((left + width * 0.5) - expected_cx).abs() < 0.5,
    "inline editor must center horizontally on node center ({expected_cx}), got left={left} width={width}"
  );
  assert!(
    ((top + height * 0.5) - expected_cy).abs() < 0.5,
    "inline editor must center vertically on node center ({expected_cy}), got top={top} height={height}"
  );
  assert!(
    (fs - (root.style.font_size as f32 * zoom)).abs() < 0.5,
    "inline editor font size must track node font size scaled by zoom"
  );

  // Before editing, root text is painted on canvas; while editing, canvas suppresses it
  // so there is zero duplicated text behind the transparent centered input.
  let before_ops = paint_board(&s, false, (1280.0, 800.0)).finish().ops;
  assert!(before_ops.iter().any(|op| matches!(
    op,
    CanvasOp::FillText { text, .. } if text.as_ref() == root.text.as_str()
  )));

  s.dispatch(BoardCommand::StartEditingNode {
    node_id: root.id.clone(),
  });
  let editing_ops = paint_board(&s, false, (1280.0, 800.0)).finish().ops;
  assert!(
    !editing_ops.iter().any(|op| matches!(
      op,
      CanvasOp::FillText { text, .. } if text.as_ref() == root.text.as_str()
    )),
    "editing node text must be hidden on canvas while inline editor is open"
  );
}

#[test]
fn standalone_tech_icon_renders_without_enclosing_box() {
  use nsh_core::canvas::CanvasOp;

  let mut s = BoardSession::new(BoardSnapshot::parse_json("{}").unwrap());
  s.dispatch(BoardCommand::SetActiveIcon {
    icon_id: "container".into(),
  });
  s.dispatch(BoardCommand::SetTool {
    tool: BoardTool::Icon,
  });
  s.dispatch(BoardCommand::PointerDown {
    screen_x: 300.0,
    screen_y: 260.0,
    button: 0,
    shift: false,
    alt: false,
    space: false,
    read_only: false,
    timestamp_ms: Some(10),
  });
  s.dispatch(BoardCommand::ClearSelection);

  let icon_node = s.snapshot().nodes[0].clone();
  assert_eq!(icon_node.kind, "icon_card");
  assert_eq!(icon_node.style.fill, "transparent");

  // Paint the single container icon directly: container glyph uses stroked lines only
  // (no enclosing card background Fill or border stroke).
  let node_ops = paint_node(Painter::new(), &icon_node, false, false)
    .finish()
    .ops;
  assert!(
    !node_ops
      .iter()
      .any(|op| matches!(op, CanvasOp::Fill(_, _) | CanvasOp::FillRect(_))),
    "standalone tech icon must not draw an enclosing card background fill"
  );
  assert_eq!(
    node_ops
      .iter()
      .filter(|op| matches!(op, CanvasOp::Stroke(_)))
      .count(),
    1,
    "standalone container icon must only emit its own glyph stroke, not a surrounding border"
  );
  assert!(
    node_ops.iter().any(|op| matches!(
      op,
      CanvasOp::FillText { text, .. } if text.as_ref() == "容器 / K8s"
    )),
    "standalone tech icon must render its caption below the icon"
  );
}
