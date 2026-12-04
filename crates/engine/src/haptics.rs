//! chiacraft (phone-controls, 12-04): a short buzz under the finger on a phone, through the
//! window's own touch feedback (`View.performHapticFeedback`): it needs no permission and follows
//! the phone's "touch feedback" setting. The touch controls call it (`touch`).

#[cfg(target_os = "android")]
pub(crate) use android::{init, perform};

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
}
