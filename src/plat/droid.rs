//! Android 版跟 Java 端（`android/app/.../MainActivity.java`）溝通的地方。
//!
//! 剪貼簿、開網址這些要在有 Looper 的執行緒上碰系統服務，所以都包成 MainActivity 的方法，
//! 這裡只負責用 JNI 呼叫它們。任何一步失敗都回 `None`／`false`，不讓 Java 的例外帶到 Rust 這邊。

use std::path::PathBuf;
use std::sync::OnceLock;

use jni::objects::{JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};

/// `android_main` 一開始填：App 自己的資料夾（`/data/data/<套件>/files`）
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_data_dir(p: PathBuf) {
    let _ = DATA_DIR.set(p);
}

pub fn data_dir() -> Option<PathBuf> {
    DATA_DIR.get().cloned()
}

/// MainActivity 的全域參照（`AndroidApp::activity_as_ptr`）。`ndk_context` 給的是 Application，
/// 叫不到 MainActivity 自己的方法
static ACTIVITY: OnceLock<usize> = OnceLock::new();

pub fn set_activity(p: *mut std::ffi::c_void) {
    let _ = ACTIVITY.set(p as usize);
}

/// 接上目前執行緒，拿到 MainActivity，做完把 Java 的例外清掉
fn with_activity<R>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    // 播放執行緒每秒都會來，接上就不放（執行緒結束時 jni 會自己解開）
    let mut env = vm.attach_current_thread_permanently().ok()?;
    // 全域參照，AndroidApp 活著就有效。借用就好，不能刪
    let act = unsafe { JObject::from_raw(*ACTIVITY.get()? as jni::sys::jobject) };
    let r = f(&mut env, &act);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    r.ok()
}

fn string_of(env: &mut JNIEnv, o: JObject) -> jni::errors::Result<Option<String>> {
    if o.is_null() {
        return Ok(None);
    }
    let s = JString::from(o);
    Ok(Some(env.get_string(&s)?.into()))
}

/// 系統語言標籤（`Locale.getDefault().toLanguageTag()`，像 `zh-Hant-TW`）
pub fn locale_tag() -> Option<String> {
    with_activity(|env, _| {
        let loc = env.call_static_method("java/util/Locale", "getDefault", "()Ljava/util/Locale;", &[])?.l()?;
        let tag = env.call_method(&loc, "toLanguageTag", "()Ljava/lang/String;", &[])?.l()?;
        string_of(env, tag)
    })
    .flatten()
}

pub fn open_url(url: &str) -> bool {
    with_activity(|env, act| {
        let s = env.new_string(url)?;
        env.call_method(act, "openUrl", "(Ljava/lang/String;)V", &[JValue::Object(&s)])?;
        Ok(())
    })
    .is_some()
}

pub fn clip_get() -> Option<String> {
    with_activity(|env, act| {
        let o = env.call_method(act, "clipGet", "()Ljava/lang/String;", &[])?.l()?;
        string_of(env, o)
    })
    .flatten()
}

pub fn media_allowed() -> bool {
    with_activity(|env, act| env.call_method(act, "mediaAllowed", "()Z", &[])?.z()).unwrap_or(false)
}

pub fn media_ask() {
    with_activity(|env, act| {
        env.call_method(act, "mediaAsk", "()V", &[])?;
        Ok(())
    });
}

/// `MainActivity.mediaRead` 的原字串（欄位以 U+001F 分隔），沒在播回 `None`
pub fn media_read(hint: &str) -> Option<String> {
    with_activity(|env, act| {
        let h = env.new_string(hint)?;
        let o = env.call_method(act, "mediaRead", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&h)])?.l()?;
        string_of(env, o)
    })
    .flatten()
}

pub fn media_art(hint: &str) -> Option<Vec<u8>> {
    with_activity(|env, act| {
        let h = env.new_string(hint)?;
        let o = env.call_method(act, "mediaArt", "(Ljava/lang/String;)[B", &[JValue::Object(&h)])?.l()?;
        if o.is_null() {
            return Ok(None);
        }
        Ok(Some(env.convert_byte_array(jni::objects::JByteArray::from(o))?))
    })
    .flatten()
}

pub fn media_cmd(hint: &str, op: i32, arg: i64) -> bool {
    with_activity(|env, act| {
        let h = env.new_string(hint)?;
        env.call_method(
            act,
            "mediaCmd",
            "(Ljava/lang/String;IJ)Z",
            &[JValue::Object(&h), JValue::Int(op), JValue::Long(arg)],
        )?
        .z()
    })
    .unwrap_or(false)
}

pub fn clip_set(text: &str) -> bool {
    with_activity(|env, act| {
        let s = env.new_string(text)?;
        env.call_method(act, "clipSet", "(Ljava/lang/String;)V", &[JValue::Object(&s)])?;
        Ok(())
    })
    .is_some()
}

/// Java 那邊來的事（在 Java 的主執行緒上發生，轉成事件迴圈的事件）
#[derive(Debug, Clone)]
pub enum Ev {
    /// 返回鍵或返回手勢
    Back,
    /// 輸入框（[`text_ask`]）的字
    Text { kind: i32, text: String, state: TextState },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextState {
    Typing,
    Done,
    Cancel,
}

static ON_EVENT: OnceLock<Box<dyn Fn(Ev) + Send + Sync>> = OnceLock::new();

pub fn on_event(f: impl Fn(Ev) + Send + Sync + 'static) {
    let _ = ON_EVENT.set(Box::new(f));
}

fn emit(e: Ev) {
    if let Some(f) = ON_EVENT.get() {
        f(e);
    }
}

/// `MainActivity.nativeBack()`
#[unsafe(no_mangle)]
pub extern "system" fn Java_work_shdf_vitrodeck_MainActivity_nativeBack(_env: JNIEnv, _cls: jni::objects::JClass) {
    emit(Ev::Back);
}

/// `MainActivity.nativeText(kind, text, state)`
#[unsafe(no_mangle)]
pub extern "system" fn Java_work_shdf_vitrodeck_MainActivity_nativeText(
    mut env: JNIEnv,
    _cls: jni::objects::JClass,
    kind: jni::sys::jint,
    text: JString,
    state: jni::sys::jint,
) {
    let text: String = env.get_string(&text).map(|s| s.into()).unwrap_or_default();
    let state = match state {
        1 => TextState::Done,
        2 => TextState::Cancel,
        _ => TextState::Typing,
    };
    emit(Ev::Text { kind, text, state });
}

/// 跳出系統輸入框，字由 [`Ev::Text`] 回來
pub fn text_ask(kind: i32, title: &str, init: &str) {
    with_activity(|env, act| {
        let t = env.new_string(title)?;
        let i = env.new_string(init)?;
        env.call_method(
            act,
            "textAsk",
            "(ILjava/lang/String;Ljava/lang/String;)V",
            &[JValue::Int(kind), JValue::Object(&t), JValue::Object(&i)],
        )?;
        Ok(())
    });
}

/// 退到背景（回桌面），程式照跑
pub fn to_back() {
    with_activity(|env, act| {
        env.call_method(act, "toBack", "()V", &[])?;
        Ok(())
    });
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(prio: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
}

/// 寫一行到 logcat（`adb logcat -s VitroDeck`）。`warn!` 與 panic 都會經過這裡，跟 diag.log 同一份內容
pub fn log(msg: &str) {
    const WARN: i32 = 5;
    if let Ok(t) = std::ffi::CString::new(msg.replace('\0', " ")) {
        unsafe {
            __android_log_write(WARN, c"VitroDeck".as_ptr(), t.as_ptr());
        }
    }
}
