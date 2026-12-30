//! Global application-level keyboard shortcuts (search, settings, tabs, zoom,
//! and layered Escape dismissal).

use std::rc::Rc;

use nsh_core::{
  element::{KeyOptions, on_key_with},
  keymap::When,
  prelude::*,
};
use uuid::Uuid;

use crate::{OpenTab, extension_commands, extension_views, zoom_controller::ZoomController};

pub(crate) struct AppShortcutsCtx {
  pub(crate) search_modal_open: Signal<bool>,
  pub(crate) settings_modal_open: Signal<bool>,
  pub(crate) about_modal_open: Signal<bool>,
  pub(crate) workspace_settings_open: Signal<bool>,
  pub(crate) graph_modal_open: Signal<bool>,
  pub(crate) version_modal_open: Signal<bool>,
  pub(crate) share_modal_open: Signal<bool>,
  pub(crate) transfer_modal_open: Signal<bool>,
  pub(crate) inline_ai_open: Signal<bool>,
  pub(crate) command_palette_open: Signal<bool>,
  pub(crate) workspace_ai_qa_open: Signal<bool>,
  pub(crate) world_switcher_open: Signal<bool>,
  pub(crate) app_menu_open: Signal<bool>,
  pub(crate) workspace_menu_open: Signal<bool>,
  pub(crate) account_menu_open: Signal<bool>,
  pub(crate) new_tab_menu_open: Signal<bool>,
  pub(crate) open_tabs: Signal<Vec<OpenTab>>,
  pub(crate) active_tab_idx: Signal<usize>,
  pub(crate) zoom_ctrl: ZoomController,
  pub(crate) on_open_search: Rc<dyn Fn()>,
  pub(crate) on_open_search_with: Rc<dyn Fn(Option<String>, bool)>,
  pub(crate) on_open_settings: Rc<dyn Fn()>,
  pub(crate) on_new_page: Rc<dyn Fn()>,
  pub(crate) on_toggle_split_pane: Rc<dyn Fn()>,
  pub(crate) on_close_tab_at: Rc<dyn Fn(usize)>,
  pub(crate) open_doc_internal: Rc<dyn Fn(Uuid, String, bool, bool)>,
  pub(crate) close_all_popovers: Rc<dyn Fn()>,
}

pub(crate) fn register_app_shortcuts(ctx: AppShortcutsCtx) {
  let AppShortcutsCtx {
    search_modal_open,
    settings_modal_open,
    about_modal_open,
    workspace_settings_open,
    graph_modal_open,
    version_modal_open,
    share_modal_open,
    transfer_modal_open,
    inline_ai_open,
    command_palette_open,
    workspace_ai_qa_open,
    world_switcher_open,
    app_menu_open,
    workspace_menu_open,
    account_menu_open,
    new_tab_menu_open,
    open_tabs,
    active_tab_idx,
    zoom_ctrl,
    on_open_search,
    on_open_search_with,
    on_open_settings,
    on_new_page,
    on_toggle_split_pane,
    on_close_tab_at,
    open_doc_internal,
    close_all_popovers,
  } = ctx;

  {
    let open_s = on_open_search;
    on_key_with(
      "shift+mod+f",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        if search_modal_open.get_untracked() {
          search_modal_open.set(false);
        } else {
          open_s();
        }
      },
    );
  }
  {
    let open_set = on_open_settings;
    on_key_with(
      "mod+,",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        if settings_modal_open.get_untracked() {
          settings_modal_open.set(false);
        } else {
          open_set();
        }
      },
    );
  }
  {
    let new_p = on_new_page;
    on_key_with(
      "mod+n",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        new_p();
      },
    );
  }
  for stroke in ["mod+k", "shift+mod+k"] {
    on_key_with(
      stroke,
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        let next = !command_palette_open.get_untracked();
        if next {
          search_modal_open.set(false);
          settings_modal_open.set(false);
          workspace_ai_qa_open.set(false);
        }
        command_palette_open.set(next);
      },
    );
  }
  {
    let toggle_split = on_toggle_split_pane;
    on_key_with(
      "mod+\\",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        toggle_split();
      },
    );
  }
  if let Some(crate::editor_view::ReadingModeSignal(reading_mode)) =
    use_context::<crate::editor_view::ReadingModeSignal>()
  {
    on_key_with(
      "alt+mod+r",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| reading_mode.update(|locked| *locked = !*locked),
    );
  }
  {
    let open_s = on_open_search_with;
    on_key_with(
      "mod+t",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        open_s(None, true);
      },
    );
  }
  {
    let close_tab = on_close_tab_at;
    let plugin_tabs = use_context::<extension_views::Views>();
    on_key_with(
      "mod+w",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        if !extension_views::close_current(plugin_tabs.as_ref()) {
          close_tab(active_tab_idx.get_untracked());
        }
      },
    );
  }
  {
    let inner = open_doc_internal.clone();
    let plugin_tabs = use_context::<extension_views::Views>();
    on_key_with(
      "ctrl+tab",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        let tabs = open_tabs.get_untracked();
        if let Some(next) = extension_views::cycle(
          plugin_tabs.as_ref(),
          tabs.len(),
          active_tab_idx.get_untracked(),
          false,
        ) {
          active_tab_idx.set(next);
          inner(tabs[next].doc_id, tabs[next].title.clone(), false, false);
        }
      },
    );
  }
  {
    let inner = open_doc_internal;
    let plugin_tabs = use_context::<extension_views::Views>();
    on_key_with(
      "shift+ctrl+tab",
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        let tabs = open_tabs.get_untracked();
        if let Some(next) = extension_views::cycle(
          plugin_tabs.as_ref(),
          tabs.len(),
          active_tab_idx.get_untracked(),
          true,
        ) {
          active_tab_idx.set(next);
          inner(tabs[next].doc_id, tabs[next].title.clone(), false, false);
        }
      },
    );
  }
  for (stroke, delta) in [
    ("mod+=", 1),
    ("shift+mod+=", 1),
    ("mod+-", -1),
    ("mod+0", 0),
  ] {
    let zc = zoom_ctrl.clone();
    on_key_with(
      stroke,
      KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
      },
      move |_| {
        if delta == 0 {
          zc.reset();
        } else {
          zc.step_by(delta);
        }
      },
    );
  }
  {
    let close_p = close_all_popovers;
    let notif_open_sig =
      use_context::<crate::notifications_panel::NotificationsController>().map(|c| c.open);
    let any_app_overlay_open = computed(move || {
      settings_modal_open.get()
        || search_modal_open.get()
        || about_modal_open.get()
        || workspace_settings_open.get()
        || graph_modal_open.get()
        || version_modal_open.get()
        || share_modal_open.get()
        || transfer_modal_open.get()
        || inline_ai_open.get()
        || command_palette_open.get()
        || workspace_ai_qa_open.get()
        || notif_open_sig.is_some_and(|s| s.get())
        || world_switcher_open.get()
        || app_menu_open.get()
        || workspace_menu_open.get()
        || account_menu_open.get()
        || new_tab_menu_open.get()
    });
    if let Some(focus) = use_context::<crate::focus_return::FocusReturn>() {
      focus.after(move || any_app_overlay_open.get());
    }
    if let Some(registry) = use_context::<extension_commands::Registry>() {
      effect(move || registry.modal_open.set(any_app_overlay_open.get()));
    }
    effect(move || {
      if !any_app_overlay_open.get() {
        return;
      }
      let close_p = close_p.clone();
      on_key_with(
        "escape",
        KeyOptions {
          when: When::Always,
          repeat: false,
          pass_through: true,
          ..KeyOptions::default()
        },
        move |_| {
          if about_modal_open.get_untracked() {
            about_modal_open.set(false);
            return;
          }
          if app_menu_open.get_untracked()
            || workspace_menu_open.get_untracked()
            || account_menu_open.get_untracked()
            || new_tab_menu_open.get_untracked()
          {
            close_p();
            return;
          }
          search_modal_open.set(false);
          settings_modal_open.set(false);
          workspace_settings_open.set(false);
          graph_modal_open.set(false);
          version_modal_open.set(false);
          share_modal_open.set(false);
          transfer_modal_open.set(false);
          inline_ai_open.set(false);
          command_palette_open.set(false);
          workspace_ai_qa_open.set(false);
          if let Some(s) = notif_open_sig {
            s.set(false);
          }
          world_switcher_open.set(false);
        },
      );
    });
  }
}
