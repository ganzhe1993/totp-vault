//! The one place this app touches JNI.
//!
//! Rune's Android host drives the surface from Kotlin, but it never publishes the
//! `Application` object that Android's credential store needs. `android-native-keyring-store`
//! reads that context from `ndk-context`, so this module:
//!
//! 1. keeps the `JavaVM*` ART passes to `JNI_OnLoad` (which we define instead of
//!    `rune::android_main!`, and pass straight through to Rune's host),
//! 2. asks `ActivityThread.currentApplication()` for the process-wide `Application`,
//! 3. hands both to `ndk-context`.
//!
//! Raw pointers stop here: every other module stays under `#![deny(unsafe_code)]`.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use jni::objects::GlobalRef;
use jni::JavaVM;

static JAVA_VM: AtomicUsize = AtomicUsize::new(0);
static APP_CONTEXT: OnceLock<GlobalRef> = OnceLock::new();
static NDK_READY: OnceLock<Result<(), String>> = OnceLock::new();

fn remember_vm(vm: *mut c_void) {
    JAVA_VM.store(vm as usize, Ordering::Release);
}

/// Initialize `ndk-context` with the VM and the app's `Application`. Idempotent: the first
/// call does the work, later calls return the same result. Blocking JNI calls only.
pub fn ensure_ndk_context() -> Result<(), String> {
    NDK_READY
        .get_or_init(|| {
            let vm_ptr = JAVA_VM.load(Ordering::Acquire) as *mut c_void;
            if vm_ptr.is_null() {
                return Err("android: JNI_OnLoad has not seen a JavaVM".to_string());
            }
            // SAFETY: `vm_ptr` is the JavaVM ART handed to JNI_OnLoad; it lives as long as
            // the process does.
            let vm = unsafe { JavaVM::from_raw(vm_ptr.cast()) }
                .map_err(|e| format!("android: JavaVM: {e}"))?;
            let mut env = vm
                .attach_current_thread()
                .map_err(|e| format!("android: attach: {e}"))?;
            // The app's own `Application` is process-wide; this is the documented way to get
            // it from JNI without an Activity handle.
            let app = env
                .call_static_method(
                    "android/app/ActivityThread",
                    "currentApplication",
                    "()Landroid/app/Application;",
                    &[],
                )
                .map_err(|e| format!("android: Application: {e}"))?
                .l()
                .map_err(|e| format!("android: Application: {e}"))?;
            if app.is_null() {
                return Err("android: no Application object yet".to_string());
            }
            let context = env
                .new_global_ref(app)
                .map_err(|e| format!("android: context: {e}"))?;
            // SAFETY: `vm_ptr` stays valid for the process lifetime, and the global reference
            // kept in APP_CONTEXT keeps the Application reachable for as long as
            // `ndk-context` points at it.
            unsafe {
                ndk_context::initialize_android_context(
                    vm_ptr,
                    context.as_obj().as_raw() as *mut c_void,
                );
            }
            let _ = APP_CONTEXT.set(context);
            Ok(())
        })
        .clone()
}

/// The Android replacement for `rune::android_main!`: remember the VM for the credential
/// store, then hand the exact arguments to Rune's host so the Activity keeps driving the app.
///
/// # Safety
/// ART calls this with a valid `JavaVM*` for the process.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn JNI_OnLoad(vm: *mut c_void, _reserved: *mut c_void) -> i32 {
    remember_vm(vm);
    // SAFETY: guaranteed by the JNI contract; `start` is the app entry point.
    unsafe { rune::__android::jni_on_load(vm, crate::start) }
}
