//! The global hotkey, through Carbon's `RegisterEventHotKey` (no Accessibility permission).
//! One registration at a time: a failed change keeps the old one, and a repeat of the same
//! setting changes nothing.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Once;

use onyx_browser::little::Hotkey;

use crate::context::AppContext;

/// Why a hotkey could not be registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyFailure {
    /// Another app owns it.
    Taken,
    /// The setting is not a usable hotkey.
    Invalid,
    System(i32),
}

/// Carbon's `eventHotKeyExistsErr`.
const EXISTS_ERR: i32 = -9878;

impl HotkeyFailure {
    pub fn from_status(status: i32) -> HotkeyFailure {
        if status == EXISTS_ERR {
            HotkeyFailure::Taken
        } else {
            HotkeyFailure::System(status)
        }
    }

    /// The toast text.
    pub fn message(self) -> &'static str {
        match self {
            HotkeyFailure::Taken => "That shortcut is taken by another app",
            _ => "That shortcut can't be used",
        }
    }
}

/// Carbon's virtual keycode for a hotkey's key (ANSI layout).
pub fn keycode(key: char) -> Option<u32> {
    let code = match key {
        'a' => 0,
        's' => 1,
        'd' => 2,
        'f' => 3,
        'h' => 4,
        'g' => 5,
        'z' => 6,
        'x' => 7,
        'c' => 8,
        'v' => 9,
        'b' => 11,
        'q' => 12,
        'w' => 13,
        'e' => 14,
        'r' => 15,
        'y' => 16,
        't' => 17,
        '1' => 18,
        '2' => 19,
        '3' => 20,
        '4' => 21,
        '6' => 22,
        '5' => 23,
        '9' => 25,
        '7' => 26,
        '8' => 28,
        '0' => 29,
        'o' => 31,
        'u' => 32,
        'i' => 34,
        'p' => 35,
        'l' => 37,
        'j' => 38,
        'k' => 40,
        'n' => 45,
        'm' => 46,
        ' ' => 49,
        // F1 to F12 are AppKit's function-key characters from U+F704.
        k if ('\u{F704}'..='\u{F70F}').contains(&k) => {
            [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111][(k as u32 - 0xF704) as usize]
        }
        _ => return None,
    };
    Some(code)
}

/// Carbon's modifier bits: Command 0x100, Shift 0x200, Option 0x800, Control 0x1000.
pub fn carbon_modifiers(h: &Hotkey) -> u32 {
    [
        (h.cmd, 0x100),
        (h.shift, 0x200),
        (h.opt, 0x800),
        (h.ctrl, 0x1000),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, bit)| bit)
    .sum()
}

/// Whatever registers hotkeys: Carbon, or a fake in tests.
pub trait Registrar {
    type Handle;
    fn register(&mut self, key: &Hotkey) -> Result<Self::Handle, HotkeyFailure>;
    /// Dropping the handle unregisters it.
    fn unregister(&mut self, handle: Self::Handle) {
        drop(handle);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    Unchanged,
    Registered,
    Disabled,
    Failed(HotkeyFailure),
}

/// The one live registration.
pub struct Slot<R: Registrar> {
    registrar: R,
    current: Option<(Hotkey, R::Handle)>,
}

impl<R: Registrar> Slot<R> {
    pub fn new(registrar: R) -> Self {
        Slot {
            registrar,
            current: None,
        }
    }

    #[cfg(test)]
    pub fn is_registered(&self) -> bool {
        self.current.is_some()
    }

    /// Brings the registration in line with the settings. A new hotkey is registered before
    /// the old one goes, so a failure leaves the old one working and there are never two.
    pub fn apply(&mut self, enabled: bool, setting: &str) -> Applied {
        if !enabled {
            return match self.current.take() {
                Some((_, h)) => {
                    self.registrar.unregister(h);
                    Applied::Disabled
                }
                None => Applied::Unchanged,
            };
        }
        let key = match Hotkey::parse(setting).and_then(|k| k.validate().map(|()| k)) {
            Ok(k) => k,
            Err(_) => return Applied::Failed(HotkeyFailure::Invalid),
        };
        if self.current.as_ref().is_some_and(|(k, _)| *k == key) {
            return Applied::Unchanged;
        }
        match self.registrar.register(&key) {
            Ok(handle) => {
                if let Some((_, old)) = self.current.replace((key, handle)) {
                    self.registrar.unregister(old);
                }
                Applied::Registered
            }
            Err(e) => Applied::Failed(e),
        }
    }

    /// Drops the registration (quit).
    pub fn clear(&mut self) {
        if let Some((_, h)) = self.current.take() {
            self.registrar.unregister(h);
        }
    }
}

// MARK: - Carbon

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

type Handler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: u32,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        keycode: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: *mut c_void,
        options: u32,
        out: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hotkey: *mut c_void) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

/// `'keyb'` and `kEventHotKeyPressed`.
const EVENT_CLASS_KEYBOARD: u32 = 0x6B65_7962;
const EVENT_HOTKEY_PRESSED: u32 = 5;
/// `'onyx'`.
const SIGNATURE: u32 = 0x6F6E_7978;

/// A live Carbon hotkey; dropping it unregisters.
pub struct Registration(*mut c_void);

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a successful `RegisterEventHotKey` and is dropped once.
        unsafe { UnregisterEventHotKey(self.0) };
    }
}

extern "C" fn on_hotkey(_call: *mut c_void, event: *mut c_void, _user: *mut c_void) -> i32 {
    let mut id = EventHotKeyId { signature: 0, id: LITTLE_ID };
    // SAFETY: `event` is the live hotkey event Carbon handed us; `id` is writable and sized.
    let status = unsafe {
        GetEventParameter(
            event,
            EVENT_PARAM_DIRECT_OBJECT,
            TYPE_EVENT_HOTKEY_ID,
            std::ptr::null_mut(),
            std::mem::size_of::<EventHotKeyId>(),
            std::ptr::null_mut(),
            (&mut id as *mut EventHotKeyId).cast(),
        )
    };
    // Carbon delivers application events on the main thread's run loop.
    if let Some(cx) = crate::context::context() {
        if status == 0 && id.id != LITTLE_ID {
            super::global::fire(&cx, id.id);
        } else {
            super::on_hotkey(&cx);
        }
    }
    0
}

/// The Little window hotkey's Carbon id; the global shortcuts take the ones after it.
const LITTLE_ID: u32 = 1;
/// `kEventParamDirectObject` ('----') and `typeEventHotKeyID` ('hkid').
const EVENT_PARAM_DIRECT_OBJECT: u32 = 0x2D2D_2D2D;
const TYPE_EVENT_HOTKEY_ID: u32 = 0x686B_6964;

static INSTALL: Once = Once::new();

struct Carbon;

impl Registrar for Carbon {
    type Handle = Registration;

    fn register(&mut self, key: &Hotkey) -> Result<Registration, HotkeyFailure> {
        register_id(key, LITTLE_ID)
    }
}

/// Registers `key` as Carbon hotkey `id` (1 is the Little window's).
pub fn register_id(key: &Hotkey, id: u32) -> Result<Registration, HotkeyFailure> {
    {
        let code = keycode(key.key).ok_or(HotkeyFailure::Invalid)?;
        INSTALL.call_once(|| {
            let spec = EventTypeSpec {
                event_class: EVENT_CLASS_KEYBOARD,
                event_kind: EVENT_HOTKEY_PRESSED,
            };
            let mut out = std::ptr::null_mut();
            // SAFETY: the target is the application's own; `spec` is read during the call; the
            // handler is a plain function that lives for the whole process.
            let status = unsafe {
                InstallEventHandler(
                    GetApplicationEventTarget(),
                    on_hotkey,
                    1,
                    &spec,
                    std::ptr::null_mut(),
                    &mut out,
                )
            };
            if status != 0 {
                eprintln!("onyx: couldn't install the hotkey handler ({status})");
            }
        });
        let mut out = std::ptr::null_mut();
        // SAFETY: `out` is writable; the application target outlives the registration.
        let status = unsafe {
            RegisterEventHotKey(
                code,
                carbon_modifiers(key),
                EventHotKeyId {
                    signature: SIGNATURE,
                    id,
                },
                GetApplicationEventTarget(),
                0,
                &mut out,
            )
        };
        if status == 0 && !out.is_null() {
            Ok(Registration(out))
        } else {
            Err(HotkeyFailure::from_status(status))
        }
    }
}

thread_local! {
    static SLOT: RefCell<Slot<Carbon>> = RefCell::new(Slot::new(Carbon));
}

/// Reads `little.hotkey_enabled` and `little.hotkey` and registers accordingly; a failure
/// shows a toast and leaves the old registration (or none).
pub fn apply(cx: &AppContext, enabled: bool, setting: &str) {
    let outcome = SLOT.with(|s| s.borrow_mut().apply(enabled, setting));
    if let Applied::Failed(e) = outcome
        && let Some(b) = crate::features::window::browser()
    {
        b.toast(e.message());
    }
    let _ = cx;
}

/// Unregisters on quit.
pub fn clear() {
    SLOT.with(|s| s.borrow_mut().clear());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn keycode_table_covers_letters_digits_space_f_keys() {
        for c in 'a'..='z' {
            assert!(keycode(c).is_some(), "{c}");
        }
        for c in '0'..='9' {
            assert!(keycode(c).is_some(), "{c}");
        }
        assert_eq!(keycode(' '), Some(49));
        let h = |s: &str| Hotkey::parse(s).unwrap().key;
        assert_eq!(keycode(h("cmd+f1")), Some(122));
        assert_eq!(keycode(h("cmd+f12")), Some(111));
        for n in 1..=12 {
            assert!(keycode(h(&format!("cmd+f{n}"))).is_some(), "f{n}");
        }
        // Letters and digits are all distinct codes.
        let mut seen = std::collections::HashSet::new();
        for c in ('a'..='z').chain('0'..='9') {
            assert!(seen.insert(keycode(c).unwrap()), "{c}");
        }
    }

    #[test]
    fn carbon_modifiers_from_hotkey() {
        let h = Hotkey::parse("ctrl+cmd+l").unwrap();
        assert_eq!(carbon_modifiers(&h), 0x1000 + 0x100);
        let h = Hotkey::parse("ctrl+opt+shift+cmd+space").unwrap();
        assert_eq!(carbon_modifiers(&h), 0x1000 + 0x800 + 0x200 + 0x100);
    }

    #[test]
    fn hotkey_exists_error_maps_to_taken() {
        assert_eq!(HotkeyFailure::from_status(-9878), HotkeyFailure::Taken);
        assert_eq!(HotkeyFailure::from_status(-50), HotkeyFailure::System(-50));
        assert_eq!(
            HotkeyFailure::Taken.message(),
            "That shortcut is taken by another app"
        );
    }

    /// Counts live handles; refuses `cmd+space`.
    struct Fake {
        live: Rc<Cell<i32>>,
    }
    struct Handle(Rc<Cell<i32>>);
    impl Drop for Handle {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }
    impl Registrar for Fake {
        type Handle = Handle;
        fn register(&mut self, key: &Hotkey) -> Result<Handle, HotkeyFailure> {
            if key.key == ' ' {
                return Err(HotkeyFailure::Taken);
            }
            self.live.set(self.live.get() + 1);
            Ok(Handle(self.live.clone()))
        }
    }

    fn slot() -> (Slot<Fake>, Rc<Cell<i32>>) {
        let live = Rc::new(Cell::new(0));
        (Slot::new(Fake { live: live.clone() }), live)
    }

    #[test]
    fn apply_keeps_old_on_failure() {
        let (mut s, live) = slot();
        assert_eq!(s.apply(true, "ctrl+cmd+l"), Applied::Registered);
        assert_eq!(
            s.apply(true, "cmd+space"),
            Applied::Failed(HotkeyFailure::Taken)
        );
        assert_eq!(live.get(), 1, "still the old one, never two");
        assert!(s.is_registered());
        assert_eq!(
            s.apply(true, "opt+space"),
            Applied::Failed(HotkeyFailure::Invalid)
        );
        assert_eq!(live.get(), 1);
        assert_eq!(s.apply(true, "ctrl+cmd+k"), Applied::Registered);
        assert_eq!(live.get(), 1, "the old one went when the new one took");
    }

    #[test]
    fn apply_with_disabled_setting_unregisters() {
        let (mut s, live) = slot();
        s.apply(true, "ctrl+cmd+l");
        assert_eq!(s.apply(false, "ctrl+cmd+l"), Applied::Disabled);
        assert_eq!(live.get(), 0);
        assert_eq!(s.apply(false, "ctrl+cmd+l"), Applied::Unchanged);
        s.apply(true, "ctrl+cmd+l");
        s.clear();
        assert_eq!(live.get(), 0);
    }

    #[test]
    fn no_double_registration_on_repeat_apply() {
        let (mut s, live) = slot();
        assert_eq!(s.apply(true, "ctrl+cmd+l"), Applied::Registered);
        assert_eq!(s.apply(true, "CMD+ctrl+L"), Applied::Unchanged);
        assert_eq!(live.get(), 1);
    }
}
