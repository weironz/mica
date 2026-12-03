//! The Activity loads libnsh.so, then starts Mica through NSH's Native.runRust.

use std::path::{Path, PathBuf};

use nsh_core::prelude::*;

use crate::storage::VaultStore;

#[cfg(target_os = "android")]
nsh::main!(nsh::Root::of::<crate::MicaApp>());

/// AppActivity is edge-to-edge. Keep the whole shell, including its absolutely
/// positioned drawers, within the part of the native view available for input.
pub(crate) fn system_frame(content: impl IntoElement) -> impl IntoElement {
  view()
    .size_full()
    .flex_col()
    .pt_safe_area()
    .px_safe_area()
    // The IME overlaps the bottom navigation inset and Android may have already
    // resized the window. NSH reports only the part still covering this surface.
    .pb(|| {
      nsh_core::element::safe_area()
        .bottom
        .max(nsh_core::element::keyboard_height())
    })
    .child(content)
}

fn profile_in(files_dir: &Path) -> Result<PathBuf, String> {
  if !files_dir.is_absolute() {
    return Err("Android 未提供应用私有目录的绝对路径".into());
  }
  Ok(files_dir.join("mica-rust-v1"))
}

#[cfg(target_os = "android")]
fn application_context<'local>(
  env: &nsh::jni::JNIEnv<'local>,
) -> nsh::jni::errors::Result<nsh::jni::objects::JObject<'local>> {
  // NSH retains an Application global reference before it starts the Rust root.
  // NewLocalRef gives this JNI frame its own reference on the calling thread.
  unsafe {
    let raw = env.get_raw();
    let local = ((**raw).NewLocalRef.expect("JNI NewLocalRef"))(
      raw,
      ndk_context::android_context().context().cast(),
    );
    if local.is_null() {
      return Err(nsh::jni::errors::Error::NullPtr("Application"));
    }
    Ok(nsh::jni::objects::JObject::from_raw(local))
  }
}

#[cfg(target_os = "android")]
pub(crate) fn profile_dir() -> Result<PathBuf, String> {
  let files_dir = nsh::with_env(|env| {
    let ctx = application_context(env)?;
    let dir = env
      .call_method(&ctx, "getFilesDir", "()Ljava/io/File;", &[])?
      .l()?;
    let path: nsh::jni::objects::JString = env
      .call_method(dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?
      .l()?
      .into();
    let path: String = env.get_string(&path)?.into();
    Ok(PathBuf::from(path))
  })
  .map_err(|e| format!("读取 Android 应用私有目录失败：{e}"))?;
  profile_in(&files_dir)
}

pub(crate) fn open_vault(profile: &Path) -> Result<VaultStore, String> {
  let db = profile.join("store.db");
  VaultStore::open_at(db.to_str().ok_or("Android 笔记库路径无效")?)
}

#[cfg(target_os = "android")]
async fn pick_document(
  action: &str,
  name: Option<&str>,
  mime: &str,
) -> Result<Option<nsh::jni::objects::GlobalRef>, String> {
  use nsh::{activity, jni::objects::JValue};
  let started = nsh::with_env(|env| {
    let action = env.new_string(action)?;
    let intent = env.new_object(
      "android/content/Intent",
      "(Ljava/lang/String;)V",
      &[JValue::Object(&action)],
    )?;
    let mime = env.new_string(mime.split(';').next().unwrap_or(mime))?;
    let category = env.new_string("android.intent.category.OPENABLE")?;
    env.call_method(
      &intent,
      "addCategory",
      "(Ljava/lang/String;)Landroid/content/Intent;",
      &[JValue::Object(&category)],
    )?;
    env.call_method(
      &intent,
      "setType",
      "(Ljava/lang/String;)Landroid/content/Intent;",
      &[JValue::Object(&mime)],
    )?;
    if let Some(name) = name {
      let key = env.new_string("android.intent.extra.TITLE")?;
      let title = env.new_string(name)?;
      env.call_method(
        &intent,
        "putExtra",
        "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&key), JValue::Object(&title)],
      )?;
    }
    // The NSH future owns its reply channel. Erase its opaque type while the JNI
    // frame is live so Rust 2024's implicit captures do not escape this callback.
    let reply: std::pin::Pin<
      Box<
        dyn Future<Output = Result<activity::ActivityResult, activity::ActivityError>>
          + Send
          + 'static,
      >,
    > = Box::pin(activity::start_for_result(env, &intent));
    Ok(reply)
  })
  .map_err(|e| e.to_string())?;
  let result = started.await.map_err(|e| e.to_string())?;
  if result.code == activity::RESULT_CANCELED {
    return Ok(None);
  }
  if result.code != activity::RESULT_OK {
    return Err("系统未完成文件选择".into());
  }
  result
    .data
    .map(Some)
    .ok_or_else(|| "系统没有返回所选文件".into())
}

/// Read through the OS-granted content URI; a document provider need not have a filesystem path.
#[cfg(target_os = "android")]
pub(crate) async fn pick_extension_file() -> Result<Option<String>, String> {
  use nsh::jni::objects::JValue;
  use std::os::fd::FromRawFd;
  let Some(intent) = pick_document("android.intent.action.OPEN_DOCUMENT", None, "*/*").await?
  else {
    return Ok(None);
  };
  crate::net::run_blocking(move || {
    let fd = nsh::with_env(|env| {
      let ctx = application_context(env)?;
      let resolver = env
        .call_method(
          ctx,
          "getContentResolver",
          "()Landroid/content/ContentResolver;",
          &[],
        )?
        .l()?;
      let uri = env
        .call_method(&intent, "getData", "()Landroid/net/Uri;", &[])?
        .l()?;
      let mode = env.new_string("r")?;
      let parcel = env
        .call_method(
          resolver,
          "openFileDescriptor",
          "(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;",
          &[JValue::Object(&uri), JValue::Object(&mode)],
        )?
        .l()?;
      env.call_method(parcel, "detachFd", "()I", &[])?.i()
    })
    .map_err(|e| e.to_string())?;
    if fd < 0 {
      return Err("系统没有返回有效的文件描述符".into());
    }
    // detachFd transfers ownership from ParcelFileDescriptor to this File.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    crate::extension_settings::read_package(file).map(Some)
  })
  .await
}

/// Android document providers return content URIs. Stream the export through the
/// granted URI and report success only after the provider has closed its output.
#[cfg(target_os = "android")]
pub(crate) async fn save_document(
  name: &str,
  mime: &str,
  bytes: &[u8],
) -> Result<Option<PathBuf>, String> {
  use nsh::jni::objects::JValue;
  let Some(intent) =
    pick_document("android.intent.action.CREATE_DOCUMENT", Some(name), mime).await?
  else {
    return Ok(None);
  };
  let bytes = bytes.to_vec();
  let location = crate::net::run_blocking(move || {
    let (stream, location) = nsh::with_env(|env| {
      let ctx = application_context(env)?;
      let resolver = env
        .call_method(
          &ctx,
          "getContentResolver",
          "()Landroid/content/ContentResolver;",
          &[],
        )?
        .l()?;
      let uri = env
        .call_method(&intent, "getData", "()Landroid/net/Uri;", &[])?
        .l()?;
      let uri_text: nsh::jni::objects::JString = env
        .call_method(&uri, "toString", "()Ljava/lang/String;", &[])?
        .l()?
        .into();
      let location: String = env.get_string(&uri_text)?.into();
      let mode = env.new_string("wt")?;
      let stream = env
        .call_method(
          &resolver,
          "openOutputStream",
          "(Landroid/net/Uri;Ljava/lang/String;)Ljava/io/OutputStream;",
          &[JValue::Object(&uri), JValue::Object(&mode)],
        )?
        .l()?;
      if stream.is_null() {
        return Err(nsh::jni::errors::Error::NullPtr("OutputStream"));
      }
      Ok((env.new_global_ref(stream)?, location))
    })
    .map_err(|e| e.to_string())?;
    let written = bytes.chunks(128 * 1024).try_for_each(|chunk| {
      nsh::with_env(|env| {
        let array = env.byte_array_from_slice(chunk)?;
        env.call_method(&stream, "write", "([B)V", &[JValue::Object(&array)])?;
        Ok(())
      })
    });
    let closed = nsh::with_env(|env| env.call_method(&stream, "close", "()V", &[])?.v());
    written
      .and(closed)
      .map(|()| location)
      .map_err(|e| e.to_string())
  })
  .await?;
  Ok(Some(PathBuf::from(location)))
}

#[cfg(test)]
mod tests {
  use super::*;
  use uuid::Uuid;

  #[component]
  fn TestSurface() -> impl IntoElement {
    system_frame(
      view()
        .test_id("android-usable-area")
        .flex_1()
        .flex_col()
        .child(crate::MicaAppInMemory::element(())),
    )
  }

  #[test]
  fn android_shell_honors_system_bars_cutouts_and_the_overlapping_keyboard() {
    use nsh_core::geometry::{px, size};
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;
    let mut config = EngineConfig::new(Root::of::<TestSurface>());
    config.viewport = size(px(390.), px(844.));
    config.environment.os = nsh_core::platform::Os::Android;
    config.environment.safe_area.top = px(32.);
    config.environment.safe_area.bottom = px(24.);
    let mut app = Headless::start(config).unwrap();
    app.wait_for("id:toggle-sidebar-btn").unwrap();
    let bounds = |app: &Headless, id: &str| {
      app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.test_id.as_deref() == Some(id))
        .unwrap()
        .bounds
    };
    let area = bounds(&app, "android-usable-area");
    assert_eq!((area.origin.y, area.size.height), (px(32.), px(788.)));
    assert!(bounds(&app, "toggle-sidebar-btn").origin.y >= px(32.));
    app.press("id:toggle-sidebar-btn").unwrap();
    app.wait_for("id:mobile-left-drawer").unwrap();
    assert!(bounds(&app, "mobile-left-drawer").origin.y >= px(32.));

    app.set_viewport(size(px(844.), px(390.))).unwrap();
    app
      .set_environment("landscape cutout, side navigation and keyboard", |env| {
        env.safe_area.left = px(44.);
        env.safe_area.top = px(0.);
        env.safe_area.right = px(30.);
        env.safe_area.bottom = px(12.);
        env.keyboard_height = px(158.);
      })
      .unwrap();
    let area = bounds(&app, "android-usable-area");
    assert_eq!((area.origin.x, area.size.width), (px(44.), px(770.)));
    assert_eq!((area.origin.y, area.size.height), (px(0.), px(232.)));
    app
      .set_environment("keyboard dismissed", |env| env.keyboard_height = px(0.))
      .unwrap();
    assert_eq!(bounds(&app, "android-usable-area").size.height, px(378.));
  }

  #[test]
  fn android_profile_reopens_notes_and_prefs_without_modifying_flutter_data() {
    let files = std::env::temp_dir().join(format!("mica-android-{}", Uuid::new_v4()));
    let legacy = files.join("mica").join("local");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("store.db"), b"old Flutter data").unwrap();
    let profile = profile_in(&files).unwrap();
    let id = Uuid::new_v4();
    {
      let vault = open_vault(&profile).unwrap();
      vault.save_markdown("local", id, "Android note").unwrap();
      vault.set_pref("theme", "dark").unwrap();
    }
    {
      let vault = open_vault(&profile).unwrap();
      assert_eq!(
        vault.load_markdown("local", id).unwrap().trim(),
        "Android note"
      );
      assert_eq!(vault.get_pref("theme").as_deref(), Some("dark"));
    }
    assert_eq!(
      std::fs::read(legacy.join("store.db")).unwrap(),
      b"old Flutter data"
    );
    assert!(profile_in(Path::new("")).is_err());
    assert!(profile_in(Path::new("relative")).is_err());
    assert!(open_vault(&legacy.join("store.db")).is_err());
    std::fs::remove_dir_all(files).unwrap();
  }
}
