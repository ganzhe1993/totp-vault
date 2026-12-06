//! iOS host: a scene-lifecycle UIKit shell for the standalone Rune app.
//!
//! iOS 26+ refuses apps linked against the current SDK that still use the legacy app-delegate
//! lifecycle. Rune's pinned host registers a scene delegate but does not declare
//! `UIWindowSceneDelegate` conformance, and its app delegate claims the pending app before
//! the scene connects, so this app supplies the two small delegates itself and embeds the
//! Rune view through the public `rune::ios::view_app` entry point.
//!
//! The view is attached only once the scene is active: created in `willConnect` it gets a
//! window that is not on screen yet, UIKit never propagates the screen scale, and Rune stays
//! at 1x. `sceneDidBecomeActive` runs with a key, visible, scaled window.
//!
//! This is the third audited `unsafe` island (with `android_jni` and the LocalAuthentication
//! calls in `gate`): objc2 exposes every Objective-C call as unsafe.

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, CString};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, NSObject};
use objc2::{define_class, msg_send, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_core_foundation::CGRect;
use objc2_foundation::NSString;

use crate::model::State;
use rune::App;

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIApplicationMain(
        argc: c_int,
        argv: *mut *mut c_char,
        principal_class_name: *const AnyObject,
        delegate_class_name: *const AnyObject,
    ) -> c_int;
}

unsafe extern "C" {
    fn objc_getProtocol(name: *const c_char) -> *const AnyProtocol;
    fn class_addProtocol(cls: *mut AnyClass, protocol: *const AnyProtocol) -> Bool;
}

thread_local! {
    /// The app is built on the main thread in `run` and moved into the view when the scene
    /// becomes active. Both happen on the main thread, hence no lock.
    static PENDING: RefCell<Option<App<State>>> = const { RefCell::new(None) };
}

/// The splash view shown from window creation until Rune's first frame is on screen.
static SPLASH: AtomicPtr<AnyObject> = AtomicPtr::new(ptr::null_mut());

/// The app background, shared by the launch screen, the window and the splash.
unsafe fn launch_color() -> *mut AnyObject {
    let Some(color_cls) = AnyClass::get(c"UIColor") else {
        return ptr::null_mut();
    };
    let name = NSString::from_str("LaunchBackground");
    // SAFETY: main-thread UIColor lookup against the compiled asset catalog.
    let color: *mut AnyObject = unsafe { msg_send![color_cls, colorNamed: &*name] };
    if !color.is_null() {
        return color;
    }
    // SAFETY: fallback to the light theme background when the asset is missing.
    unsafe {
        msg_send![
            color_cls,
            colorWithRed: 0.957f64,
            green: 0.969f64,
            blue: 0.961f64,
            alpha: 1.0f64
        ]
    }
}

/// Removes the splash once Rune has drawn its first frame (`on_ready`).
pub fn hide_splash() {
    let splash = SPLASH.swap(ptr::null_mut(), Ordering::AcqRel);
    if splash.is_null() {
        return;
    }
    // SAFETY: called on the main thread while the superview still retains the splash.
    unsafe {
        let _: () = msg_send![splash, removeFromSuperview];
    }
}

struct SceneIvars {
    window: RefCell<Option<Retained<AnyObject>>>,
    attached: Cell<bool>,
}

impl Default for SceneIvars {
    fn default() -> Self {
        Self {
            window: RefCell::new(None),
            attached: Cell::new(false),
        }
    }
}

define_class!(
    /// The application delegate only has to let UIKit finish launching; the scene delegate
    /// creates the window, as iOS 26 requires.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TotpIosAppDelegate"]
    #[ivars = ()]
    struct AppDelegate;

    impl AppDelegate {
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Option<Retained<Self>> {
            let this = this.set_ivars(());
            // SAFETY: NSObject's init initializes a freshly allocated instance.
            unsafe { msg_send![super(this), init] }
        }

        #[unsafe(method(application:didFinishLaunchingWithOptions:))]
        fn did_finish_launching(
            &self,
            _application: *mut AnyObject,
            _options: *mut AnyObject,
        ) -> Bool {
            Bool::YES
        }
    }
);

define_class!(
    /// Scene delegate: owns the window and attaches the Rune view once the scene is active.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TotpIosSceneDelegate"]
    #[ivars = SceneIvars]
    struct SceneDelegate;

    impl SceneDelegate {
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Option<Retained<Self>> {
            let this = this.set_ivars(SceneIvars::default());
            // SAFETY: NSObject's init initializes a freshly allocated instance.
            unsafe { msg_send![super(this), init] }
        }

        #[unsafe(method(window))]
        fn window(&self) -> *mut AnyObject {
            self.ivars()
                .window
                .borrow()
                .as_ref()
                .map_or(ptr::null_mut(), |w| Retained::as_ptr(w) as *mut AnyObject)
        }

        #[unsafe(method(scene:willConnectToSession:options:))]
        fn will_connect_to_session(
            &self,
            scene: *mut AnyObject,
            _session: *mut AnyObject,
            _options: *mut AnyObject,
        ) {
            if scene.is_null() {
                return;
            }
            // SAFETY: UIKit calls this on the main thread with a live UIWindowScene.
            unsafe {
                let Some(window_cls) = AnyClass::get(c"UIWindow") else {
                    return;
                };
                let allocated: *mut AnyObject = msg_send![window_cls, alloc];
                let raw: *mut AnyObject = msg_send![allocated, initWithWindowScene: scene];
                let Some(window) = Retained::from_raw(raw) else {
                    return;
                };
                let Some(vc_cls) = AnyClass::get(c"UIViewController") else {
                    return;
                };
                let root: Retained<AnyObject> = msg_send![vc_cls, new];
                let _: () = msg_send![&*window, setRootViewController: &*root];

                // Splash: the launch screen's color + logo, kept above the Rune view until
                // `on_ready` fires. This hides the Metal shader compilation / first-frame gap.
                let mut bounds: CGRect = msg_send![&*window, bounds];
                if bounds.size.width == 0.0 || bounds.size.height == 0.0 {
                    if let Some(screen_cls) = AnyClass::get(c"UIScreen") {
                        let screen: *mut AnyObject = msg_send![screen_cls, mainScreen];
                        if !screen.is_null() {
                            bounds = msg_send![screen, bounds];
                        }
                    }
                }
                if let Some(splash_cls) = AnyClass::get(c"UIView") {
                    let alloc: *mut AnyObject = msg_send![splash_cls, alloc];
                    let raw: *mut AnyObject = msg_send![alloc, initWithFrame: bounds];
                    if let Some(splash) = Retained::from_raw(raw) {
                        let color = launch_color();
                        if !color.is_null() {
                            let _: () = msg_send![&*splash, setBackgroundColor: color];
                        }
                        let _: () = msg_send![&*splash, setAutoresizingMask: 18usize];
                        if let Some(image_cls) = AnyClass::get(c"UIImage") {
                            let name = NSString::from_str("LaunchLogo");
                            let image: *mut AnyObject =
                                msg_send![image_cls, imageNamed: &*name];
                            if !image.is_null() {
                                if let Some(iv_cls) = AnyClass::get(c"UIImageView") {
                                    let iv_alloc: *mut AnyObject = msg_send![iv_cls, alloc];
                                    let iv: *mut AnyObject =
                                        msg_send![iv_alloc, initWithImage: image];
                                    let logo = 120.0;
                                    let frame = CGRect {
                                        origin: objc2_core_foundation::CGPoint {
                                            x: (bounds.size.width - logo) / 2.0,
                                            y: (bounds.size.height - logo) / 2.0,
                                        },
                                        size: objc2_core_foundation::CGSize {
                                            width: logo,
                                            height: logo,
                                        },
                                    };
                                    let _: () = msg_send![iv, setFrame: frame];
                                    let _: () = msg_send![iv, setContentMode: 1isize];
                                    let _: () = msg_send![iv, setAutoresizingMask: 45usize];
                                    let _: () = msg_send![&*splash, addSubview: iv];
                                    drop(Retained::from_raw(iv));
                                }
                            }
                        }
                        let _: () = msg_send![&*window, addSubview: &*splash];
                        SPLASH.store(Retained::as_ptr(&splash) as *mut AnyObject, Ordering::Release);
                        drop(splash);
                    }
                }

                let _: () = msg_send![&*window, makeKeyAndVisible];
                *self.ivars().window.borrow_mut() = Some(window);
            }
        }

        #[unsafe(method(sceneDidBecomeActive:))]
        fn scene_did_become_active(&self, _scene: *mut AnyObject) {
            if self.ivars().attached.replace(true) {
                return;
            }
            let window = self.ivars().window.borrow();
            let Some(window) = window.as_ref() else {
                return;
            };
            let Some(app) = PENDING.with(|slot| slot.borrow_mut().take()) else {
                return;
            };
            // SAFETY: main thread, window is key and visible, UIKit objects stay alive through
            // the window retained in ivars.
            unsafe {
                let mut bounds: CGRect = msg_send![&**window, bounds];
                if bounds.size.width == 0.0 || bounds.size.height == 0.0 {
                    if let Some(screen_cls) = AnyClass::get(c"UIScreen") {
                        let screen: *mut AnyObject = msg_send![screen_cls, mainScreen];
                        if !screen.is_null() {
                            bounds = msg_send![screen, bounds];
                        }
                    }
                }
                let screen: *mut AnyObject = msg_send![&**window, screen];
                let screen_scale: f64 = msg_send![screen, scale];
                let root: *mut AnyObject = msg_send![&**window, rootViewController];
                let host: *mut AnyObject = msg_send![root, view];
                let view = rune::ios::view_app(app) as *mut AnyObject;
                if view.is_null() {
                    return;
                }
                let _: () = msg_send![view, setFrame: bounds];
                let _: () = msg_send![view, setAutoresizingMask: 18usize];
                // The view is born at 1x; set the scale explicitly instead of relying on a
                // propagation UIKit skipped while the window was off screen.
                let _: () = msg_send![view, setContentScaleFactor: screen_scale];
                let _: () = msg_send![host, addSubview: view];
                let _: () = msg_send![view, setNeedsLayout];
                let _: () = msg_send![view, layoutIfNeeded];
                // Match the supported Swift host: wake alone does not restart the frame loop,
                // `resume` (Event::Foregrounded) does.
                rune::ios::ffi::rune_ios_view_resume(view.cast());
                rune::ios::ffi::rune_ios_view_wake(view.cast());
                // Balance view_app's +1; the superview retains the view.
                drop(Retained::from_raw(view));
            }
        }
    }
);

/// Hosts `app` in a scene-based UIKit application. Must be called on the main thread and
/// does not return while the app is running.
pub fn run(app: App<State>) {
    assert!(
        MainThreadMarker::new().is_some(),
        "rune: iOS apps must start on the main thread"
    );
    PENDING.with(|slot| *slot.borrow_mut() = Some(app));

    // Force both classes to register before any UIKit lookup by name.
    let _ = AppDelegate::class();
    let scene = SceneDelegate::class();
    // SAFETY: UIKit is linked, and the protocols exist once UIKit is loaded.
    unsafe {
        let protocol = objc_getProtocol(c"UIWindowSceneDelegate".as_ptr());
        if !protocol.is_null() {
            let _ = class_addProtocol(scene as *const AnyClass as *mut AnyClass, protocol);
        }
        let app_delegate = objc_getProtocol(c"UIApplicationDelegate".as_ptr());
        if !app_delegate.is_null() {
            let _ = class_addProtocol(
                AppDelegate::class() as *const AnyClass as *mut AnyClass,
                app_delegate,
            );
        }
    }

    let delegate_name = NSString::from_str("TotpIosAppDelegate");
    let args: Vec<CString> = std::env::args_os()
        .map(|arg| {
            use std::os::unix::ffi::OsStrExt;
            CString::new(arg.as_os_str().as_bytes()).unwrap_or_default()
        })
        .collect();
    let mut argv: Vec<*mut c_char> = args.iter().map(|arg| arg.as_ptr() as *mut c_char).collect();
    // SAFETY: called on the main thread with the default UIApplication principal class and
    // the delegate class we just registered.
    let status = unsafe {
        UIApplicationMain(
            argv.len() as c_int,
            argv.as_mut_ptr(),
            ptr::null(),
            (&*delegate_name as *const NSString).cast::<AnyObject>(),
        )
    };
    if status != 0 {
        eprintln!("rune: UIApplicationMain exited with status {status}");
    }
}
