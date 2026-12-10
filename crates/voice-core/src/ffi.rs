//! JNI bridge for `org.voicecompanion.core.VoiceCore` (Kotlin). The surface is deliberately tiny:
//! JSON commands + polling for events and audio, so the Kotlin shell stays thin.

use jni::objects::{JByteArray, JClass, JShortArray, JString};
use jni::sys::{jint, jlong, jstring};
use jni::JNIEnv;

use crate::api::Core;

struct Handle {
    core: Core,
    /// Data of the last frame returned by `nativeNextAudio`, fetched by `nativeTakeAudioData`.
    pending: std::sync::Mutex<Vec<u8>>,
}

fn handle<'a>(h: jlong) -> Option<&'a Handle> {
    if h == 0 {
        None
    } else {
        // SAFETY: created by Box::into_raw in nativeOpen and freed only in nativeClose.
        Some(unsafe { &*(h as *const Handle) })
    }
}

fn jstr(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|j| j.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_org_voicecompanion_core_VoiceCore_nativeOpen(
    mut env: JNIEnv,
    _c: JClass,
    db_path: JString,
) -> jlong {
    let path: String = match env.get_string(&db_path) {
        Ok(s) => s.into(),
        Err(_) => return 0,
    };
    match Core::open(path) {
        Ok(core) => Box::into_raw(Box::new(Handle {
            core,
            pending: Default::default(),
        })) as jlong,
        Err(e) => {
            let _ = env.throw_new("java/lang/IllegalStateException", e.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_org_voicecompanion_core_VoiceCore_nativeClose(
    _env: JNIEnv,
    _c: JClass,
    h: jlong,
) {
    if h != 0 {
        // SAFETY: pointer from nativeOpen; Kotlin guarantees a single close.
        drop(unsafe { Box::from_raw(h as *mut Handle) });
    }
}

#[no_mangle]
pub extern "system" fn Java_org_voicecompanion_core_VoiceCore_nativeCall(
    mut env: JNIEnv,
    _c: JClass,
    h: jlong,
    cmd: JString,
) -> jstring {
    let Some(hd) = handle(h) else {
        return jstr(&mut env, r#"{"ok":false,"error":"closed"}"#);
    };
    let cmd: String = match env.get_string(&cmd) {
        Ok(s) => s.into(),
        Err(_) => return jstr(&mut env, r#"{"ok":false,"error":"bad string"}"#),
    };
    let out = hd.core.call(&cmd);
    jstr(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_org_voicecompanion_core_VoiceCore_nativePushAudio(
    env: JNIEnv,
    _c: JClass,
    h: jlong,
    pcm: JShortArray,
    len: jint,
) {
    let Some(hd) = handle(h) else { return };
    let n = len.max(0) as usize;
    let mut buf = vec![0i16; n];
    if env.get_short_array_region(&pcm, 0, &mut buf).is_ok() {
        hd.core.push_audio(&buf);
    }
}

#[no_mangle]
pub extern "system" fn Java_org_voicecompanion_core_VoiceCore_nativePollEvent(
    mut env: JNIEnv,
    _c: JClass,
    h: jlong,
    timeout_ms: jint,
) -> jstring {
    let Some(hd) = handle(h) else {
        return std::ptr::null_mut();
    };
    match hd.core.poll_event(timeout_ms.max(0) as u64) {
        Some(e) => jstr(&mut env, &e),
        None => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_voicecompanion_core_VoiceCore_nativeNextAudio(
    mut env: JNIEnv,
    _c: JClass,
    h: jlong,
    timeout_ms: jint,
) -> jstring {
    let Some(hd) = handle(h) else {
        return std::ptr::null_mut();
    };
    match hd.core.next_audio(timeout_ms.max(0) as u64) {
        Some(f) => {
            *hd.pending.lock().unwrap() = f.data;
            jstr(&mut env, &f.header)
        }
        None => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_voicecompanion_core_VoiceCore_nativeTakeAudioData<'l>(
    env: JNIEnv<'l>,
    _c: JClass,
    h: jlong,
) -> JByteArray<'l> {
    let data = handle(h)
        .map(|hd| std::mem::take(&mut *hd.pending.lock().unwrap()))
        .unwrap_or_default();
    env.byte_array_from_slice(&data).unwrap_or_default()
}
