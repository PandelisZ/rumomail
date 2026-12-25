use gpui_mobile::android::jni as host;
use jni::{
    jni_sig, jni_str,
    objects::{JObject, JValue},
};
use rumomail_core::{Error, Result, mcp::SecretStore};
use serde_json::{Value, json};
use std::sync::Mutex;

static RESPONSES: Mutex<Option<async_channel::Sender<Value>>> = Mutex::new(None);

pub fn listen() -> async_channel::Receiver<Value> {
    let (tx, rx) = async_channel::unbounded();
    *RESPONSES.lock().unwrap() = Some(tx);
    rx
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_rumomail_preview_MailActivity_submit(
    _: *mut jni::sys::JNIEnv,
    _: jni::sys::jclass,
    response: jni::sys::jstring,
) {
    let _ = host::with_env(|env| {
        // The Java caller owns this local reference for the duration of submit.
        let obj = unsafe { JObject::from_raw(env, response) };
        if let Ok(value) = serde_json::from_str(&host::get_string(env, &obj))
            && let Ok(slot) = RESPONSES.lock()
            && let Some(tx) = slot.as_ref()
        {
            let _ = tx.try_send(value);
        }
        Ok(())
    });
}

pub fn call(payload: Value) -> Result<Option<String>> {
    host::with_env(|env| {
        let activity = host::activity(env)?;
        let arg = env
            .new_string(payload.to_string())
            .map_err(|e| e.to_string())?;
        let result = env.call_method(
            &activity,
            jni_str!("bridge"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &[JValue::Object(&arg)],
        );
        if result.is_err() {
            env.exception_clear();
        }
        let obj = result.and_then(|v| v.l()).map_err(|e| e.to_string())?;
        Ok((!obj.is_null()).then(|| host::get_string(env, &obj)))
    })
    .map_err(|_| Error::Invalid("Android could not complete the request.".into()))
}

pub struct Keystore;
impl SecretStore for Keystore {
    fn get(&self, name: &str) -> Result<Option<String>> {
        call(json!({"op":"secret","action":"get","name":name}))
    }
    fn set(&self, name: &str, value: &str) -> Result<()> {
        call(json!({"op":"secret","action":"set","name":name,"value":value})).map(|_| ())
    }
    fn delete(&self, name: &str) -> Result<()> {
        call(json!({"op":"secret","action":"delete","name":name})).map(|_| ())
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_rumomail_preview_MailActivity_validAddresses(
    _: *mut jni::sys::JNIEnv,
    _: jni::sys::jclass,
    text: jni::sys::jstring,
) -> jni::sys::jboolean {
    host::with_env(|env| {
        // Borrow the Java argument inside this JNI frame.
        let obj = unsafe { JObject::from_raw(env, text) };
        Ok(crate::mailbox::addresses(&host::get_string(env, &obj)).is_ok())
    })
    .unwrap_or(false)
}
