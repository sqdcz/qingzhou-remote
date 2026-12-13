use jni::{
    objects::{JClass, JString},
    sys::jstring,
    JNIEnv,
};
use qzoj_proto::sunshine_route;

fn result(env: &mut JNIEnv, value: Result<String, String>) -> jstring {
    match value {
        Ok(s) => env
            .new_string(s)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        Err(message) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", message);
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeSunshineProbe(
    mut env: JNIEnv,
    _: JClass,
    host: JString,
) -> jstring {
    let target: String = match env.get_string(&host) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    let probe = sunshine_route::probe(&target);
    // Only transport failures during bridge startup are retryable. Invalid XML or IDs fail closed.
    if target == sunshine_route::BRIDGE {
        if let Err(message) = &probe {
            if matches!(message.as_str(), "无法读取 Sunshine 主机信息" | "Sunshine 响应不完整") {
                let _ = env.throw_new("java/io/IOException", message);
                return std::ptr::null_mut();
            }
        }
    }
    result(&mut env, probe)
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeSunshineDirect(
    mut env: JNIEnv,
    _: JClass,
    hosts: JString,
    mode: JString,
    id: JString,
) -> jstring {
    let mut read = |arg: &JString| {
        env.get_string(arg)
            .map(String::from)
            .map_err(|_| "参数无效".to_string())
    };
    let value = (|| {
        let targets: Vec<String> =
            serde_json::from_str(&read(&hosts)?).map_err(|_| "候选主机无效".to_string())?;
        Ok(sunshine_route::direct(&targets, &read(&mode)?, &read(&id)?).unwrap_or_default())
    })();
    result(&mut env, value)
}
