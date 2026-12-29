//! Running on Android.
//!
//! An Android app is a library the system loads into an activity; its entry point is
//! `android_main(app: AndroidApp)`, not `main`. winit can build its event loop there only from that
//! `AndroidApp`, and `App::run` is where the loop is built — so the host passes the handle over
//! first:
//!
//! ```ignore
//! #[no_mangle]
//! fn android_main(app: gizmo::app::android::AndroidApp) {
//!     gizmo::app::android::set_app(app);
//!     my_game::app().run().expect("the game could not start");
//! }
//! ```

use std::sync::OnceLock;

pub use winit::platform::android::activity::AndroidApp;

static APP: OnceLock<AndroidApp> = OnceLock::new();

/// Hands the activity to the engine. Call it once, before `App::run`; a second call is ignored
/// (the process has one activity).
pub fn set_app(app: AndroidApp) {
    let _ = APP.set(app);
}

/// The activity [`set_app`] was given.
#[must_use]
pub fn app() -> Option<AndroidApp> {
    APP.get().cloned()
}

/// Mounts an asset pack the APK carries — `name` in its `assets/` (cargo-apk's
/// `[package.metadata.android] assets` folder), written by [`gizmo_core::vfs::write_pack`]: every
/// file in it becomes readable through [`gizmo_core::vfs`] at its path, as the pack the browser
/// fetches does. A game whose files are not compiled in mounts its packs here before `App::run`.
/// Returns how many files it held.
///
/// The pack is not held in memory: its files are read from the APK as they are asked for. That needs it stored
/// in the APK as it is. `aapt` compresses what it does not know to be compressed already, and cargo-apk lets it
/// in a release build; such a pack is unpacked at every start into a file of the app's own, which Android frees
/// with the app, and only without room for that into memory. A pack whose name ends as a compressed format's
/// does (`assets.ogg`) is stored as it is.
///
/// # Errors
/// Before [`set_app`], when the APK has no such asset, or when it is not a pack.
pub fn mount_pack(name: &str) -> Result<usize, String> {
    let app = app().ok_or("the activity was not handed over (set_app)")?;
    let file = std::ffi::CString::new(name).map_err(|_| format!("{name}: a NUL in the name"))?;
    let mut asset = app
        .asset_manager()
        .open(&file)
        .ok_or_else(|| format!("{name}: not in the APK's assets"))?;
    let mounted = if let Ok(part) = asset.open_file_descriptor() {
        gizmo_core::vfs::mount_pack_part(part.fd.into(), part.offset as u64, part.size as u64)
    } else {
        match unpacked(&app, name, &mut asset) {
            Ok((file, size)) => gizmo_core::vfs::mount_pack_part(file, 0, size),
            Err(e) => {
                tracing::warn!(error = %e, name, "[Android] the asset pack is held in memory");
                let bytes = asset.buffer().map_err(|e| format!("{name}: {e}"))?;
                gizmo_core::vfs::mount_pack(bytes)
            }
        }
    };
    mounted.map_err(|e| format!("{name}: {e}"))
}

/// A compressed asset's bytes in a file of the app's own, and how many they are. The file has no name by the
/// time it is filled, so nothing is left of it when the app goes, however it goes.
fn unpacked(
    app: &AndroidApp,
    name: &str,
    asset: &mut impl std::io::Read,
) -> std::io::Result<(std::fs::File, u64)> {
    let dir = app
        .internal_data_path()
        .ok_or(std::io::ErrorKind::NotFound)?;
    let path = dir.join(format!("{}.unpacked", name.replace('/', "_")));
    let mut file = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    let mut part = vec![0; 1 << 20];
    let mut size = 0;
    loop {
        let n = asset.read(&mut part)?;
        if n == 0 {
            return Ok((file, size));
        }
        std::io::Write::write_all(&mut file, &part[..n])?;
        size += n as u64;
    }
}

/// Shows or hides the status and navigation bars — a tablet's taskbar with them — over the
/// game. Hidden, a swipe from the edge shows them for a moment and they go again by themselves.
///
/// What [`WindowMode`](gizmo_core::window::WindowMode) does on Android: `Fullscreen` hides them,
/// `Windowed` shows them. winit's own fullscreen does nothing there, so a game asking for it kept
/// the bars, and on a tablet the taskbar covered the bottom of the game. Hidden, the window also
/// reaches into the screen's cutout (a camera hole), which Android otherwise leaves as a black
/// strip down one side of a landscape game. The first call also starts listening to the window's
/// insets ([`window_insets`]).
///
/// The bars are the window's views, which Android lets only its UI thread touch, and the engine
/// runs on its own thread; so this hands the activity a `Runnable` to run there
/// (`Activity.runOnUiThread`). The `Runnable` is a class of ours, `com.bdrtr.gizmo.SystemBars`
/// (`android/SystemBars.java`), carried in the library as dex and loaded from memory
/// (`InMemoryDexClassLoader`, API 26 — the apps' minimum). Rebuild it with `scripts/android-dex.sh`.
///
/// Does nothing before [`set_app`]. A failure is logged, never raised: the game runs on with
/// the bars.
pub(crate) fn set_system_bars(visible: bool) {
    let Some(app) = app() else { return };
    if let Err(e) = run_system_bars(&app, visible) {
        tracing::warn!(error = %e, visible, "[Android] the system bars could not be changed");
    }
}

/// What the system covers of each edge of the window, `[left, top, right, bottom]` in physical
/// pixels, as Android last told the window: its bars where shown, its camera hole or notch, its
/// curved edges (`SystemBars.java` listens; the engine's `SafeArea` takes them in). Zero until
/// Android has told it, and on a phone too old to say (API < 28 says the bars only).
pub(crate) fn window_insets() -> [i32; 4] {
    INSETS
        .each_ref()
        .map(|i| i.load(std::sync::atomic::Ordering::Relaxed))
}

static INSETS: [std::sync::atomic::AtomicI32; 4] =
    [const { std::sync::atomic::AtomicI32::new(0) }; 4];

/// `SystemBars.insets`, which the UI thread calls whenever the window's insets change.
extern "system" fn on_insets(
    _env: jni::JNIEnv,
    _class: jni::objects::JClass,
    left: jni::sys::jint,
    top: jni::sys::jint,
    right: jni::sys::jint,
    bottom: jni::sys::jint,
) {
    for (slot, v) in INSETS.iter().zip([left, top, right, bottom]) {
        slot.store(v, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The dex of `SystemBars.java`.
static SYSTEM_BARS_DEX: &[u8] = include_bytes!("../android/system_bars.dex");

/// The loaded `SystemBars` class, kept for the process: its class loader holds the dex.
static SYSTEM_BARS_CLASS: OnceLock<jni::objects::GlobalRef> = OnceLock::new();

/// The gamepads among the system's input devices: each one's id and name.
#[cfg(feature = "gamepad")]
pub(crate) fn gamepads() -> Result<Vec<(i32, String)>, String> {
    use jni::objects::{JIntArray, JString, JValue};
    /// `InputDevice.SOURCE_GAMEPAD` and `SOURCE_JOYSTICK`.
    const PADS: [i32; 2] = [0x401, 0x0100_0010];
    let app = app().ok_or("the activity was not handed over (set_app)")?;
    // SAFETY: as in `run_system_bars`: the process's `JavaVM*`, which outlives the app.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    // (a frame of its own: this thread never returns to Java, which is what frees local references)
    let found = env.with_local_frame(64, |env| -> jni::errors::Result<Vec<(i32, String)>> {
        let class = "android/view/InputDevice";
        let ids = env
            .call_static_method(class, "getDeviceIds", "()[I", &[])?
            .l()?;
        let ids = JIntArray::from(ids);
        let mut devices = vec![0; env.get_array_length(&ids)? as usize];
        env.get_int_array_region(&ids, 0, &mut devices)?;
        let mut pads = Vec::new();
        for id in devices {
            let device = env
                .call_static_method(
                    class,
                    "getDevice",
                    "(I)Landroid/view/InputDevice;",
                    &[JValue::Int(id)],
                )?
                .l()?;
            if device.is_null() {
                continue; // unplugged since
            }
            let sources = env.call_method(&device, "getSources", "()I", &[])?.i()?;
            if PADS.iter().any(|pad| sources & pad == *pad) {
                let name = env
                    .call_method(&device, "getName", "()Ljava/lang/String;", &[])?
                    .l()?;
                let name = JString::from(name);
                let name: String = env.get_string(&name)?.into();
                pads.push((id, name));
            }
        }
        Ok(pads)
    });
    if found.is_err() && env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    found.map_err(|e| e.to_string())
}

fn run_system_bars(app: &AndroidApp, visible: bool) -> Result<(), String> {
    use jni::objects::{JClass, JObject, JValue};
    // SAFETY: android-activity hands out the process's `JavaVM*` and the activity's global
    // `jobject`; both live as long as the app.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    // SAFETY: the activity's global reference, from the same handle; borrowed, never deleted
    // (`JObject` frees nothing when dropped).
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let result = (|| -> jni::errors::Result<()> {
        let class = match SYSTEM_BARS_CLASS.get() {
            Some(class) => class,
            None => {
                // SAFETY: the buffer is the static dex, alive for the process; Java only reads it.
                let dex = unsafe {
                    env.new_direct_byte_buffer(
                        SYSTEM_BARS_DEX.as_ptr().cast_mut(),
                        SYSTEM_BARS_DEX.len(),
                    )
                }?;
                let parent = env
                    .call_method(
                        &activity,
                        "getClassLoader",
                        "()Ljava/lang/ClassLoader;",
                        &[],
                    )?
                    .l()?;
                let loader = env.new_object(
                    "dalvik/system/InMemoryDexClassLoader",
                    "(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V",
                    &[JValue::Object(&dex), JValue::Object(&parent)],
                )?;
                let name = env.new_string("com.bdrtr.gizmo.SystemBars")?;
                let class = env
                    .call_method(
                        &loader,
                        "loadClass",
                        "(Ljava/lang/String;)Ljava/lang/Class;",
                        &[JValue::Object(&name)],
                    )?
                    .l()?;
                // (its one native method, before anything of it can run: a class loaded from memory has
                // no library to find a `Java_…` symbol in)
                let insets = jni::NativeMethod {
                    name: "insets".into(),
                    sig: "(IIII)V".into(),
                    fn_ptr: on_insets as *mut std::ffi::c_void,
                };
                let own = JClass::from(env.new_local_ref(&class)?);
                env.register_native_methods(&own, &[insets])?;
                let global = env.new_global_ref(class)?;
                let _ = SYSTEM_BARS_CLASS.set(global);
                SYSTEM_BARS_CLASS.get().expect("just set")
            }
        };
        let class = JClass::from(env.new_local_ref(class.as_obj())?);
        let runnable = env.new_object(
            &class,
            "(Landroid/app/Activity;Z)V",
            &[JValue::Object(&activity), JValue::Bool(visible.into())],
        )?;
        env.call_method(
            &activity,
            "runOnUiThread",
            "(Ljava/lang/Runnable;)V",
            &[JValue::Object(&runnable)],
        )?;
        Ok(())
    })();
    if let Err(e) = result {
        // A Java exception stays pending on the thread until cleared, and the next JNI call
        // would abort the process.
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        return Err(e.to_string());
    }
    Ok(())
}
