//! Android TLS setup for the Nym gateway client.
//!
//! `reqwest` on Android verifies certificates through `rustls-platform-verifier`.
//! That crate panics unless it has been given the process JavaVM and Android
//! context before the first TLS handshake.

#![allow(unsafe_code)]

use std::sync::OnceLock;

static INIT: OnceLock<Result<(), String>> = OnceLock::new();

pub fn ensure_initialized() -> Result<(), String> {
    INIT.get_or_init(initialize).clone()
}

fn initialize() -> Result<(), String> {
    let android = ndk_context::android_context();
    if android.vm().is_null() || android.context().is_null() {
        return Err("Android TLS context is not available".to_string());
    }

    // SAFETY: tao stores the process JavaVM in ndk-context during activity
    // creation, before the Tauri entry point runs.
    let vm = unsafe { jni::JavaVM::from_raw(android.vm().cast()) };
    vm.attach_current_thread(|env| {
        // SAFETY: tao stores the application Context as a global JNI reference
        // that remains valid for the process. A local ref is created before use.
        let global = unsafe { jni::objects::JObject::from_raw(env, android.context().cast()) };
        let context = env.new_local_ref(global)?;
        rustls_platform_verifier::android::init_with_env(env, context)
    })
    .map_err(|err| format!("Android TLS verifier init failed: {err}"))
}
