//! macOS native-termination bridge and its reply lifecycle.
//!
//! ## Why the bridge exists
//!
//! Tao's bundled AppKit delegate class (`TaoAppDelegateParent`) implements
//! `applicationWillTerminate:` but **not** `applicationShouldTerminate:`. AppKit sends
//! `applicationShouldTerminate:` for every quit it initiates itself — the Dock menu Quit,
//! logout/restart/shutdown, and the standard `quit` AppleEvent. Without the method the
//! runtime applies the default reply (`NSTerminateNow`), so those paths kill the process
//! directly and never reach Tauri's `RunEvent::ExitRequested` dirty-project guard. The
//! custom Quit menu / Cmd+Q route (`app/quit` menu event → `AppHandle::exit`) is NOT
//! affected: it already flows through the guard.
//!
//! ## AppKit reply lifecycle — designed decision
//!
//! `applicationShouldTerminate:` can answer in three ways (AppKit
//! `NSApplicationTerminateReply`):
//!
//! - `NSTerminateCancel`: AppKit aborts the terminate; `terminate:` returns to its
//!   caller and the quit AppleEvent replies `userCanceledErr` (-128). The pending
//!   quit/logout *transaction* stays open as long as this process stays alive; a
//!   process that exits while a logout is pending releases its hold and the logout
//!   proceeds.
//! - `NSTerminateNow`: AppKit finishes the transaction itself — it sends
//!   `applicationWillTerminate:`, tears the AppKit application down and exits the
//!   process.
//! - `NSTerminateLater`: AppKit keeps servicing the run loop and waits for the app to
//!   call `[NSApplication replyToApplicationShouldTerminate:]` (`YES` → as
//!   `NSTerminateNow`, `NO` → as `NSTerminateCancel`); the quit AppleEvent reply is
//!   deferred until then.
//!
//! **Decision: keep cancel-then-exit (option 1).** The IMP below always replies
//! `NSTerminateCancel` and requests exit through Tauri (`AppHandle::exit(0)`), so
//! *every* quit path — menu, Cmd+Q, Dock, logout, AppleEvent — shares one guard with
//! identical prompt/cancel/clean-exit behavior. This deliberately matches the menu-quit
//! flow rather than returning `NSTerminateNow`: Tauri's own exit machinery (window
//! teardown, state flush) must run in both cases.
//!
//! The alternative (option 2) — reply `NSTerminateLater`, stash the pending reply, and
//! call `replyToApplicationShouldTerminate:YES` after the frontend confirms — is the
//! AppKit-correct continuation of the original quit/logout transaction (AppKit itself
//! would complete it, so loginwindow sees a successful quit), but it is **rejected**:
//! the `NSTerminateNow`-style completion bypasses the Tauri exit machinery the whole
//! guard is built around. AppKit exits the process underneath `app.run()`, so Tauri's
//! `RunEvent::Exit` chain, plugin `on_exit` hooks and window teardown never run; every
//! teardown side effect would need a hand-maintained replica inside
//! `applicationWillTerminate:`, kept in sync with Tauri upgrades — exactly the second
//! exit path ADR-0036 decided against ("keeping one exit path to test"). Option 2 also
//! defers the reply across an IPC round trip while AppKit holds the deferred-terminate
//! state on the main thread, a wedge risk our guard does not need: the confirmation is
//! a discard-confirmation ("Unsaved changes will be lost"), not AppKit's save-during-
//! terminate document flow, so `NSTerminateLater` buys nothing. Revisit this decision
//! only if a real-logout verification (manual; forbidden to automate here) shows
//! loginwindow aborting the logout on the cancel reply instead of continuing once this
//! process exits.
//!
//! **Exact logout-transaction semantics under option 1 (design, with the honest
//! limit):** with a dirty project the logout is *interrupted, not completed* — AppKit
//! reports the cancel to loginwindow and the session cannot end while this process
//! keeps running with unsaved work; the unsaved-changes prompt shows exactly as for a
//! Dock quit. When the user confirms, the app exits itself through clean Tauri
//! teardown and the pending logout session continues (a process that exits while
//! logout is pending releases its hold). When the user cancels, the app stays alive
//! and the logout is aborted for the session. A clean project takes the same
//! cancel-then-exit route within one run-loop turn, so logout proceeds with no visible
//! prompt. The one behavior this design cannot guarantee (unverifiable without a real
//! logout) is the loginwindow variant that aborts the logout *immediately* on the
//! cancel reply: the app would still exit on confirmation, but the user would have to
//! log out a second time — no data loss either way, because the guard, not AppKit,
//! owns the "may we lose work" decision.
//!
//! Recorded side effect: with a dirty project, a logout is aborted until the user
//! confirms (AppKit treats `NSTerminateCancel` as "this app prevented logout"); once
//! confirmed the app exits itself and logout can proceed. A clean project exits
//! immediately.
//!
//! ## Upstream pin and fallback policy
//!
//! Pinned upstream surface: **tao 0.34.5** (the `Cargo.lock` `name = "tao"` pin),
//! delegate class `TaoAppDelegateParent` (`platform_impl/macos/app_delegate.rs`).
//! Fallback policy (upstream-proof): if a Tao upgrade renames the delegate class, or
//! grows its own `applicationShouldTerminate:` (the install detects the existing
//! selector), we log loudly and install nothing — the app degrades to the pre-bridge
//! behavior instead of failing to launch. Revisit this module whenever `tao` in
//! `Cargo.lock` changes.
//!
//! Tested headlessly here (method addition, idempotence, missing-class
//! fallback, IMP fallback reply without an app handle, and the exact WARNING
//! lines the degrade path prints); the end-to-end Dock/AppleEvent quit flow is
//! verified against the built native app by hand.

#![cfg(target_os = "macos")]

use std::ffi::CString;
use std::sync::OnceLock;

use objc2::ffi::{class_addMethod, class_getInstanceMethod, objc_lookUpClass};
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::sel;

/// The Tao delegate class (tao 0.34.5, `platform_impl/macos/app_delegate.rs`).
const TAO_DELEGATE_CLASS: &str = "TaoAppDelegateParent";

/// ObjC type encoding of `- (NSUInteger)applicationShouldTerminate:(NSApplication *)sender`:
/// `L` (unsigned long return, NSApplicationTerminateReply) + `@` (self) + `:` (cmd) + `@` (sender).
const SHOULD_TERMINATE_TYPES: &[u8] = b"L@:@\0";

/// NSApplicationTerminateReply values (AppKit).
const NSTERMINATE_CANCEL: u64 = 0;
const NSTERMINATE_NOW: u64 = 1;

static TERMINATE_APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();

/// The IMP. Declines AppKit's termination and hands the exit request to Tauri, whose
/// `RunEvent::ExitRequested` handler owns the dirty-project guard (prompt → confirm →
/// `app_quit_confirmed` → clean exit). Without a stored app handle (a terminate arriving
/// before startup completes) reply `NSTerminateNow` so shutdown matches stock Tao instead
/// of wedging the launch.
extern "C-unwind" fn application_should_terminate(
    _this: *const AnyObject,
    _cmd: Sel,
    _sender: *const AnyObject,
) -> u64 {
    match TERMINATE_APP_HANDLE.get() {
        Some(handle) => {
            eprintln!("AuraStitch: native terminate: routed through the Tauri quit guard");
            handle.exit(0);
            NSTERMINATE_CANCEL
        }
        None => {
            eprintln!(
                "AuraStitch: native terminate: no app handle yet; allowing AppKit termination"
            );
            NSTERMINATE_NOW
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BridgeInstall {
    Installed,
    AlreadyInstalled,
    /// The delegate class was not found (upstream renamed it). No interception.
    DelegateClassMissing,
    /// The selector already exists on the class (upstream grew its own
    /// `applicationShouldTerminate:`). Respect upstream; no interception.
    MethodAlreadyPresent,
}

/// The single log line for an install outcome; `None` for the silent
/// [`BridgeInstall::AlreadyInstalled`]. The unit tests pin these exact strings
/// because stderr (→ the app log) is the only observable trace of the degrade
/// path in a real run: if a Tao upgrade changes the delegate, one of these
/// WARNING lines is what support logs must be able to grep for.
fn install_log_message(outcome: BridgeInstall) -> Option<String> {
    match outcome {
        BridgeInstall::Installed => Some(format!(
            "AuraStitch: macOS terminate bridge installed on {TAO_DELEGATE_CLASS} \
             (Dock quit / logout / quit AppleEvent now pass the dirty-project guard)"
        )),
        BridgeInstall::DelegateClassMissing => Some(format!(
            "AuraStitch: WARNING tao delegate class '{TAO_DELEGATE_CLASS}' not found; \
             Dock-quit/logout will bypass the unsaved-changes guard (tao version changed?)"
        )),
        BridgeInstall::MethodAlreadyPresent => Some(format!(
            "AuraStitch: WARNING '{TAO_DELEGATE_CLASS}' already implements \
             applicationShouldTerminate:; leaving the upstream behavior in place"
        )),
        BridgeInstall::AlreadyInstalled => None,
    }
}

/// Store the app handle the IMP consults and add the selector to `TAO_DELEGATE_CLASS`.
/// Idempotent: a second call reports [`BridgeInstall::AlreadyInstalled`].
pub(crate) fn install_terminate_bridge(handle: tauri::AppHandle) -> BridgeInstall {
    if TERMINATE_APP_HANDLE.set(handle).is_err() {
        return BridgeInstall::AlreadyInstalled;
    }
    let outcome = add_should_terminate_method_to(TAO_DELEGATE_CLASS);
    if let Some(message) = install_log_message(outcome) {
        eprintln!("{message}");
    }
    outcome
}

fn add_should_terminate_method_to(class_name: &str) -> BridgeInstall {
    let Some(cls) = lookup_class(class_name) else {
        return BridgeInstall::DelegateClassMissing;
    };
    let sel = sel!(applicationShouldTerminate:);
    if !unsafe { class_getInstanceMethod(cls as *const AnyClass, sel) }.is_null() {
        return BridgeInstall::MethodAlreadyPresent;
    }
    let imp: Imp = unsafe {
        // SAFETY: signature-correct IMP for the encoding below; the runtime calls it only
        // through ObjC dispatch with (id, SEL, id) arguments. `Imp` is `C-unwind`, so the
        // transmute stays within the same ABI family.
        let f: unsafe extern "C-unwind" fn(*const AnyObject, Sel, *const AnyObject) -> u64 =
            application_should_terminate;
        std::mem::transmute(f)
    };
    let types = SHOULD_TERMINATE_TYPES.as_ptr().cast();
    let added =
        unsafe { class_addMethod(cls as *const AnyClass as *mut AnyClass, sel, imp, types) };
    if added.as_bool() {
        BridgeInstall::Installed
    } else {
        BridgeInstall::MethodAlreadyPresent
    }
}

/// Look up a registered ObjC class by name; `None` when absent.
fn lookup_class(name: &str) -> Option<&'static AnyClass> {
    let c_name = CString::new(name).ok()?;
    let ptr = unsafe { objc_lookUpClass(c_name.as_ptr()) };
    if ptr.is_null() {
        None
    } else {
        // SAFETY: objc_lookUpClass returned a live, never-unregistered class pointer,
        // already typed as *const AnyClass.
        Some(unsafe { &*ptr })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::class;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::ClassBuilder;
    use std::ffi::CStr;

    /// The raw add-method helper works on a locally registered stand-in class:
    /// first install adds the selector, a second install reports already-present,
    /// and a fresh instance answers the selector. Without an app handle the IMP
    /// must reply `NSTerminateNow` (the stock-Tao fallback contract).
    #[test]
    fn selector_adds_to_class_and_imp_falls_back() {
        // A unique name per test run; ObjC classes cannot be re-registered.
        static TEST_CLASS_INDEX: std::sync::atomic::AtomicU32 =
            std::sync::atomic::AtomicU32::new(0);
        let name = CString::new(format!(
            "TerminateBridgeTest{:02}",
            TEST_CLASS_INDEX.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ))
        .unwrap();
        let builder =
            ClassBuilder::new(name.as_c_str(), class!(NSObject)).expect("fresh class name");
        let cls = builder.register();

        let first = add_should_terminate_method_to(name.to_str().unwrap());
        assert_eq!(first, BridgeInstall::Installed);
        let second = add_should_terminate_method_to(name.to_str().unwrap());
        assert_eq!(second, BridgeInstall::MethodAlreadyPresent);

        let instance_raw: *mut AnyObject = unsafe { msg_send![cls, new] };
        let instance = unsafe { Retained::from_raw(instance_raw) }
            .expect("ObjC `new` must yield a live object");

        // Unit tests never construct a real AppHandle, so the IMP must take the
        // documented no-handle fallback rather than wedge or crash.
        let reply: u64 = unsafe {
            msg_send![&*instance, applicationShouldTerminate: std::ptr::null::<AnyObject>()]
        };
        assert_eq!(reply, NSTERMINATE_NOW);
    }

    /// A missing delegate class must be reported, not panicked on (graceful degradation
    /// across tao upgrades).
    #[test]
    fn missing_class_reports_delegate_class_missing() {
        assert_eq!(
            add_should_terminate_method_to("NoSuchDelegateClass_F05"),
            BridgeInstall::DelegateClassMissing
        );
    }

    /// P2 fallback-robustness: every [`BridgeInstall`] outcome must be surfaced, and
    /// the degrade path must be observable — these are the exact WARNING lines
    /// `install_terminate_bridge` eprintlns (stderr → the app log) when the pinned
    /// upstream surface (`TaoAppDelegateParent`, tao 0.34.5 per `Cargo.lock`) changes
    /// shape. The upstream selector-respect case must be equally loud and
    /// distinguishable from the missing-class case, and the installed line must not
    /// read as a warning.
    #[test]
    fn install_outcome_log_lines_pin_the_degrade_path() {
        let missing = install_log_message(BridgeInstall::DelegateClassMissing)
            .expect("missing-class degrade must log");
        assert!(missing.starts_with("AuraStitch: WARNING "), "{missing}");
        assert!(missing.contains(TAO_DELEGATE_CLASS), "{missing}");
        assert!(missing.contains("not found"), "{missing}");
        assert!(
            missing.contains("bypass the unsaved-changes guard"),
            "{missing}"
        );
        assert!(missing.contains("tao version changed?"), "{missing}");

        let upstream = install_log_message(BridgeInstall::MethodAlreadyPresent)
            .expect("upstream-selector degrade must log");
        assert!(upstream.starts_with("AuraStitch: WARNING "), "{upstream}");
        assert!(
            upstream.contains("already implements applicationShouldTerminate:"),
            "{upstream}"
        );
        assert!(
            upstream.contains("leaving the upstream behavior in place"),
            "{upstream}"
        );

        let installed = install_log_message(BridgeInstall::Installed).expect("install must log");
        assert!(installed.starts_with("AuraStitch: "), "{installed}");
        assert!(!installed.contains("WARNING"), "{installed}");
        assert!(installed.contains("bridge installed on"), "{installed}");
        assert!(installed.contains(TAO_DELEGATE_CLASS), "{installed}");

        assert!(install_log_message(BridgeInstall::AlreadyInstalled).is_none());
    }

    /// The Tao upstream pin the bridge is built against must stay visible in the
    /// module docs: this compiles only while the doc
    /// comment still names the pinned version, forcing a docs revisit together with
    /// the class/selector check whenever `tao` changes in `Cargo.lock`.
    #[test]
    fn module_docs_name_the_tao_pin() {
        const TAO_PIN_DOC: &str = include_str!("macos_terminate.rs");
        assert!(
            TAO_PIN_DOC.contains("tao 0.34.5"),
            "module docs must record the pinned tao version; Cargo.lock pin changed?"
        );
        assert!(
            TAO_PIN_DOC.contains(TAO_DELEGATE_CLASS),
            "module docs must record the pinned delegate class"
        );
    }

    /// Pin the selector encoding: NSUInteger return + (id, SEL, id) arguments. AppKit
    /// dispatch does not validate it, but introspection and future maintainers rely on it.
    #[test]
    fn selector_encoding_is_pinned() {
        assert_eq!(
            CStr::from_bytes_with_nul(SHOULD_TERMINATE_TYPES).unwrap(),
            c"L@:@"
        );
    }
}
