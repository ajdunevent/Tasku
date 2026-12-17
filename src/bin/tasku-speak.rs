//! Reads reminder titles aloud with eSpeak NG, then exits.

use std::ffi::{CString, c_char, c_int, c_short, c_uint, c_void};
use std::process::ExitCode;
use std::time::Duration;

use gio::prelude::*;
use glib::Variant;

const PAUSE: Duration = Duration::from_secs(2);
const DBUS_TIMEOUT_MS: i32 = 2000;

const AUDIO_OUTPUT_SYNCHRONOUS: c_int = 2;
const POS_CHARACTER: c_int = 1;
const ESPEAK_CHARS_UTF8: c_uint = 1;
const PA_SAMPLE_S16LE: c_int = 3;
const PA_STREAM_PLAYBACK: c_int = 1;
const CALL_AUDIO_MODE_CALL: u32 = 1;
const MM_CALL_STATE_TERMINATED: i32 = 7;

#[repr(C)]
struct EspeakVoice {
    name: *const c_char,
    languages: *const c_char,
    identifier: *const c_char,
    gender: u8,
    age: u8,
    variant: u8,
    xx1: u8,
    score: c_int,
    spare: *mut c_void,
}

#[repr(C)]
struct PaSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

type SynthCallback = unsafe extern "C" fn(*mut c_short, c_int, *mut c_void) -> c_int;

#[link(name = "espeak-ng")]
unsafe extern "C" {
    fn espeak_Initialize(
        output: c_int,
        buflength: c_int,
        path: *const c_char,
        options: c_int,
    ) -> c_int;
    fn espeak_SetSynthCallback(callback: SynthCallback);
    fn espeak_SetVoiceByProperties(voice: *mut EspeakVoice) -> c_int;
    fn espeak_Synth(
        text: *const c_void,
        size: usize,
        position: c_uint,
        position_type: c_int,
        end_position: c_uint,
        flags: c_uint,
        unique_identifier: *mut c_uint,
        user_data: *mut c_void,
    ) -> c_int;
    fn espeak_Terminate() -> c_int;
}

#[link(name = "pulse-simple")]
#[link(name = "pulse")]
unsafe extern "C" {
    fn pa_simple_new(
        server: *const c_char,
        name: *const c_char,
        dir: c_int,
        dev: *const c_char,
        stream_name: *const c_char,
        spec: *const PaSampleSpec,
        map: *const c_void,
        attr: *const c_void,
        error: *mut c_int,
    ) -> *mut c_void;
    fn pa_simple_write(
        s: *mut c_void,
        data: *const c_void,
        bytes: usize,
        error: *mut c_int,
    ) -> c_int;
    fn pa_simple_drain(s: *mut c_void, error: *mut c_int) -> c_int;
    fn pa_simple_free(s: *mut c_void);
}

thread_local! {
    static SAMPLES: std::cell::RefCell<Vec<i16>> = const { std::cell::RefCell::new(Vec::new()) };
}

unsafe extern "C" fn collect(samples: *mut c_short, count: c_int, _events: *mut c_void) -> c_int {
    if !samples.is_null() && count > 0 {
        // SAFETY: eSpeak NG passes `count` valid samples.
        let slice = unsafe { std::slice::from_raw_parts(samples, count as usize) };
        SAMPLES.with(|buffer| buffer.borrow_mut().extend_from_slice(slice));
    }
    0
}

struct Speaker {
    rate: u32,
}

impl Speaker {
    fn new(language: &str) -> Option<Self> {
        let rate = unsafe { espeak_Initialize(AUDIO_OUTPUT_SYNCHRONOUS, 0, std::ptr::null(), 0) };
        if rate <= 0 {
            eprintln!("Could not start eSpeak NG");
            return None;
        }
        unsafe { espeak_SetSynthCallback(collect) };
        if !set_language(language) && !set_language("en") {
            eprintln!("No eSpeak NG voice for {language}");
            return None;
        }
        Some(Self { rate: rate as u32 })
    }

    fn say(&self, text: &str) {
        let Ok(text) = CString::new(text) else {
            return;
        };
        SAMPLES.with(|buffer| buffer.borrow_mut().clear());
        let result = unsafe {
            espeak_Synth(
                text.as_ptr().cast(),
                text.as_bytes_with_nul().len(),
                0,
                POS_CHARACTER,
                0,
                ESPEAK_CHARS_UTF8,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if result != 0 {
            eprintln!("eSpeak NG could not read the text: {result}");
            return;
        }
        let samples = SAMPLES.with(|buffer| std::mem::take(&mut *buffer.borrow_mut()));
        self.play(&samples);
    }

    fn play(&self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        let spec = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: self.rate,
            channels: 1,
        };
        let name = c"Tasku";
        let stream = c"Reminder";
        let mut error = 0;
        unsafe {
            let simple = pa_simple_new(
                std::ptr::null(),
                name.as_ptr(),
                PA_STREAM_PLAYBACK,
                std::ptr::null(),
                stream.as_ptr(),
                &spec,
                std::ptr::null(),
                std::ptr::null(),
                &mut error,
            );
            if simple.is_null() {
                eprintln!("Could not open the sound output: {error}");
                return;
            }
            if pa_simple_write(
                simple,
                samples.as_ptr().cast(),
                std::mem::size_of_val(samples),
                &mut error,
            ) == 0
            {
                pa_simple_drain(simple, &mut error);
            }
            pa_simple_free(simple);
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        unsafe { espeak_Terminate() };
    }
}

fn set_language(language: &str) -> bool {
    let Ok(languages) = CString::new(language) else {
        return false;
    };
    let mut voice = EspeakVoice {
        name: std::ptr::null(),
        languages: languages.as_ptr(),
        identifier: std::ptr::null(),
        gender: 0,
        age: 0,
        variant: 0,
        xx1: 0,
        score: 0,
        spare: std::ptr::null_mut(),
    };
    unsafe { espeak_SetVoiceByProperties(&mut voice) == 0 }
}

/// An eSpeak NG language such as `pt-br`, from a locale such as `pt_BR.UTF-8`.
fn language_of(locale: &str) -> Option<String> {
    let base = locale.split(['.', '@']).next()?.trim();
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    Some(base.replace('_', "-").to_lowercase())
}

fn system_language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .and_then(|locale| language_of(&locale))
        .unwrap_or_else(|| "en".to_owned())
}

fn property(
    bus: &gio::DBusConnection,
    name: &str,
    path: &str,
    interface: &str,
    property: &str,
) -> Result<Variant, glib::Error> {
    bus.call_sync(
        Some(name),
        path,
        "org.freedesktop.DBus.Properties",
        "Get",
        Some(&(interface, property).to_variant()),
        Some(glib::VariantTy::new("(v)").expect("valid type")),
        gio::DBusCallFlags::NO_AUTO_START,
        DBUS_TIMEOUT_MS,
        gio::Cancellable::NONE,
    )
    .map(|reply| reply.child_value(0).as_variant().unwrap_or(reply))
}

fn missing(err: &glib::Error) -> bool {
    err.matches(gio::DBusError::ServiceUnknown) || err.matches(gio::DBusError::NameHasNoOwner)
}

/// Without feedbackd nothing says to stay quiet.
fn feedback_allows(session: &gio::DBusConnection) -> bool {
    match property(
        session,
        "org.sigxcpu.Feedback",
        "/org/sigxcpu/Feedback",
        "org.sigxcpu.Feedback",
        "Profile",
    ) {
        Ok(profile) => profile.str() == Some("full"),
        Err(err) => missing(&err),
    }
}

fn call_audio_active(session: &gio::DBusConnection) -> bool {
    property(
        session,
        "org.mobian_project.CallAudio",
        "/org/mobian_project/CallAudio",
        "org.mobian_project.CallAudio",
        "AudioMode",
    )
    .ok()
    .and_then(|mode| mode.get::<u32>())
    .is_some_and(|mode| mode == CALL_AUDIO_MODE_CALL)
}

fn modem_call_active(system: &gio::DBusConnection) -> bool {
    let Ok(reply) = system.call_sync(
        Some("org.freedesktop.ModemManager1"),
        "/org/freedesktop/ModemManager1",
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
        None,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        DBUS_TIMEOUT_MS,
        gio::Cancellable::NONE,
    ) else {
        return false;
    };
    let objects = reply.child_value(0);
    objects.iter().any(|entry| {
        let Some(calls) = entry
            .child_value(1)
            .iter()
            .find(|interface| {
                interface.child_value(0).str() == Some("org.freedesktop.ModemManager1.Modem.Voice")
            })
            .and_then(|interface| {
                glib::VariantDict::new(Some(&interface.child_value(1))).lookup_value("Calls", None)
            })
        else {
            return false;
        };
        calls.iter().any(|call| {
            call.str().is_some_and(|path| {
                property(
                    system,
                    "org.freedesktop.ModemManager1",
                    path,
                    "org.freedesktop.ModemManager1.Call",
                    "State",
                )
                .ok()
                .and_then(|state| state.get::<i32>())
                .is_some_and(|state| state != MM_CALL_STATE_TERMINATED)
            })
        })
    })
}

struct Buses {
    session: Option<gio::DBusConnection>,
    system: Option<gio::DBusConnection>,
}

impl Buses {
    fn new() -> Self {
        Self {
            session: gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok(),
            system: gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok(),
        }
    }

    fn may_speak(&self) -> bool {
        let session_ok = self
            .session
            .as_ref()
            .is_none_or(|bus| feedback_allows(bus) && !call_audio_active(bus));
        session_ok && !self.system.as_ref().is_some_and(modem_call_active)
    }
}

fn main() -> ExitCode {
    let titles: Vec<String> = std::env::args()
        .skip(1)
        .filter(|title| !title.trim().is_empty())
        .collect();
    if titles.is_empty() {
        return ExitCode::SUCCESS;
    }
    let buses = Buses::new();
    let Some(speaker) = Speaker::new(&system_language()) else {
        return ExitCode::FAILURE;
    };
    for title in titles {
        std::thread::sleep(PAUSE);
        if !buses.may_speak() {
            break;
        }
        speaker.say(&title);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::language_of;

    #[test]
    fn languages_from_locales() {
        assert_eq!(language_of("pt_BR.UTF-8").as_deref(), Some("pt-br"));
        assert_eq!(language_of("de_DE@euro").as_deref(), Some("de-de"));
        assert_eq!(language_of("en").as_deref(), Some("en"));
        assert_eq!(language_of("C.UTF-8"), None);
        assert_eq!(language_of(""), None);
    }
}
