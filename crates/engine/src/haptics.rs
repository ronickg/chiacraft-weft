//! chiacraft (phone-controls, 12-04): a short buzz under the finger on a phone, through the
//! window's own touch feedback (`View.performHapticFeedback`): it needs no permission and follows
//! the phone's "touch feedback" setting. The touch controls call it (`touch`).
//! Also the navigation bar's insets (`nav_bar_insets`), from the same window, for the touch
//! controls' safe area.

#[cfg(target_os = "android")]
pub(crate) use android::{init, nav_bar_insets, perform};

#[cfg(target_os = "android")]
mod android {
    use std::cell::OnceCell;

    use jni::errors::Error;
    use jni::objects::{JObject, JValue};
    use jni::refs::Global;
    use jni::vm::JavaVM;
    use jni::{jni_sig, jni_str};

    use crate::AndroidApp;

    thread_local! {
        // Touches arrive on the game's event loop thread, which calls this.
        static APP: OnceCell<AndroidApp> = const { OnceCell::new() };
    }

    pub(crate) fn init(app: AndroidApp) {
        APP.with(|cell| {
            let _ = cell.set(app);
        });
    }

    /// `constant`: one of Android's `HapticFeedbackConstants` (1 a key's tick, 0 a long press).
    pub(crate) fn perform(constant: i32) {
        let result = APP.with(|cell| {
            let app = cell.get().ok_or(Error::NullPtr("Android activity"))?;
            JavaVM::singleton()?.attach_current_thread(|env| {
                let raw = app.activity_as_ptr() as jni::sys::jobject;
                // SAFETY: The borrowed global reference is valid while app is alive.
                let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
                let window = env
                    .call_method(&*activity, jni_str!("getWindow"), jni_sig!("()Landroid/view/Window;"), &[])?
                    .l()?;
                let view = env
                    .call_method(&window, jni_str!("getDecorView"), jni_sig!("()Landroid/view/View;"), &[])?
                    .l()?;
                env.call_method(&view, jni_str!("performHapticFeedback"), jni_sig!("(I)Z"), &[JValue::Int(constant)])?;
                Ok::<(), Error>(())
            })
        });
        if let Err(e) = result {
            log::warn!("Android haptics: {e}");
        }
    }

    /// The navigation bar's insets, physical pixels: left, top, right, bottom. In landscape a
    /// phone with the three buttons keeps them on a side (the Galaxy A22: 90 px on the right, see-
    /// through over the game, 12-04); with gestures, a strip along the bottom. `None` before the
    /// window is laid out. Only the navigation bar: the camera's cut-out stays in use (Ronald,
    /// 12-03), and the status bar is hidden in the game.
    pub(crate) fn nav_bar_insets() -> Option<[i32; 4]> {
        let result = APP.with(|cell| {
            let app = cell.get().ok_or(Error::NullPtr("Android activity"))?;
            JavaVM::singleton()?.attach_current_thread(|env| {
                let raw = app.activity_as_ptr() as jni::sys::jobject;
                // SAFETY: The borrowed global reference is valid while app is alive.
                let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
                let window = env
                    .call_method(&*activity, jni_str!("getWindow"), jni_sig!("()Landroid/view/Window;"), &[])?
                    .l()?;
                let view = env
                    .call_method(&window, jni_str!("getDecorView"), jni_sig!("()Landroid/view/View;"), &[])?
                    .l()?;
                let insets = env
                    .call_method(&view, jni_str!("getRootWindowInsets"), jni_sig!("()Landroid/view/WindowInsets;"), &[])?
                    .l()?;
                if insets.as_raw().is_null() {
                    return Ok(None);
                }
                if AndroidApp::sdk_version() >= 30 {
                    // Android 11: the navigation bars' own insets, shown or not.
                    let kind = env
                        .call_static_method(jni_str!("android/view/WindowInsets$Type"), jni_str!("navigationBars"), jni_sig!("()I"), &[])?
                        .i()?;
                    let sides = env
                        .call_method(&insets, jni_str!("getInsets"), jni_sig!("(I)Landroid/graphics/Insets;"), &[JValue::Int(kind)])?
                        .l()?;
                    let mut out = [0; 4];
                    for (o, name) in out
                        .iter_mut()
                        .zip([jni_str!("left"), jni_str!("top"), jni_str!("right"), jni_str!("bottom")])
                    {
                        *o = env.get_field(&sides, name, jni_sig!("I"))?.i()?;
                    }
                    Ok(Some(out))
                } else {
                    // Older: the stable insets (the bars as if shown), the top one the status bar's.
                    let mut out = [0; 4];
                    for (o, name) in out.iter_mut().zip([
                        jni_str!("getStableInsetLeft"),
                        jni_str!("getStableInsetTop"),
                        jni_str!("getStableInsetRight"),
                        jni_str!("getStableInsetBottom"),
                    ]) {
                        *o = env.call_method(&insets, name, jni_sig!("()I"), &[])?.i()?;
                    }
                    out[1] = 0;
                    Ok(Some(out))
                }
            })
        });
        result.unwrap_or_else(|e: Error| {
            log::warn!("Android insets: {e}");
            None
        })
    }
}
