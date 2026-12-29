// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! Android 平台实现：通过 JNI 调用 Android 系统能力。
//!
//! 由 `zynova-android` 入口在 `android_main` 中构造并注入：
//! `AndroidPlatform::new(vm, activity_global_ref)`。
//! 注意：本模块只在 Android 目标编译；桌面构建完全跳过。

use std::path::PathBuf;
use std::sync::Arc;

use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::JNIEnv;
use jni::JavaVM;
use zynova_core::{CoreError, CoreResult};

use crate::Platform;

/// Android 平台。持有 JVM 与 Activity 的全局引用，可在任意线程调用。
pub struct AndroidPlatform {
    vm: JavaVM,
    activity: GlobalRef,
}

impl AndroidPlatform {
    /// 构造：`activity` 为当前 NativeActivity（本身是 Context）。
    pub fn new(vm: JavaVM, activity: GlobalRef) -> Self {
        Self { vm, activity }
    }

    /// 在当前线程拿到 JNIEnv 执行操作。未附着的线程会被永久附着。
    fn with_env<T>(&self, f: impl FnOnce(&mut JNIEnv) -> jni::errors::Result<T>) -> CoreResult<T> {
        self.vm
            .attach_current_thread_permanently()
            .map_err(jni_err("附着 JVM 线程失败"))?;
        let mut env = self
            .vm
            .get_env()
            .map_err(jni_err("获取 JNIEnv 失败（线程未附着）"))?;
        match f(&mut env) {
            Ok(v) => Ok(v),
            Err(e) => {
                // 清掉 Java 侧异常，避免影响后续调用
                let _ = env.exception_clear();
                Err(jni_err("JNI 调用失败")(e))
            }
        }
    }

    fn activity(&self) -> &JObject<'_> {
        self.activity.as_obj()
    }
}

fn jni_err(context: &'static str) -> impl Fn(jni::errors::Error) -> CoreError {
    move |e| CoreError::platform(format!("{context}: {e}"))
}

impl Platform for AndroidPlatform {
    fn app_base_dir(&self) -> CoreResult<PathBuf> {
        // 优先外部 App 专属目录（/storage/emulated/0/Android/data/<pkg>/files，
        // 无需存储权限）。注意 getExternalFilesDir 需要 String 参数，必须显式传 null。
        let external = self.with_env(|env| {
            let obj = env
                .call_method(
                    self.activity(),
                    "getExternalFilesDir",
                    "(Ljava/lang/String;)Ljava/io/File;",
                    &[JValue::Object(&JObject::null())],
                )?
                .l()?;
            if obj.is_null() {
                return Ok(String::new());
            }
            let s = env.call_method(&obj, "getAbsolutePath", "()Ljava/lang/String;", &[])?;
            let jstr: JString = s.l()?.into();
            let text = env.get_string(&jstr)?.to_string_lossy().into_owned();
            Ok(text)
        })?;
        if !external.is_empty() {
            return Ok(PathBuf::from(external));
        }
        // 回退：内部私有目录 getFilesDir()（无参数签名）
        self.with_env(|env| {
            let obj = env
                .call_method(self.activity(), "getFilesDir", "()Ljava/io/File;", &[])?
                .l()?;
            let s = env.call_method(&obj, "getAbsolutePath", "()Ljava/lang/String;", &[])?;
            let jstr: JString = s.l()?.into();
            let text = env.get_string(&jstr)?.to_string_lossy().into_owned();
            Ok(PathBuf::from(text))
        })
    }

    fn saf_read(&self, uri: &str) -> CoreResult<Vec<u8>> {
        self.with_env(|env| {
            let uri_obj = parse_uri(env, uri)?;
            let resolver = env
                .call_method(
                    self.activity(),
                    "getContentResolver",
                    "()Landroid/content/ContentResolver;",
                    &[],
                )?
                .l()?;
            let stream = env
                .call_method(
                    &resolver,
                    "openInputStream",
                    "(Landroid/net/Uri;)Ljava/io/InputStream;",
                    &[JValue::Object(&uri_obj)],
                )?
                .l()?;
            let buffer = env.new_byte_array(64 * 1024)?;
            let mut out = Vec::new();
            loop {
                let n = env
                    .call_method(&stream, "read", "([B)I", &[JValue::Object(&buffer)])?
                    .i()?;
                if n <= 0 {
                    break;
                }
                let mut chunk = vec![0i8; n as usize];
                env.get_byte_array_region(&buffer, 0, &mut chunk)?;
                out.extend(chunk.iter().map(|b| *b as u8));
            }
            Ok(out)
        })
    }

    fn saf_write(&self, uri: &str, data: &[u8]) -> CoreResult<()> {
        self.with_env(|env| {
            let uri_obj = parse_uri(env, uri)?;
            let resolver = env
                .call_method(
                    self.activity(),
                    "getContentResolver",
                    "()Landroid/content/ContentResolver;",
                    &[],
                )?
                .l()?;
            let stream = env
                .call_method(
                    &resolver,
                    "openOutputStream",
                    "(Landroid/net/Uri;)Ljava/io/OutputStream;",
                    &[JValue::Object(&uri_obj)],
                )?
                .l()?;
            // 分块写入（每次 64KiB）
            let chunk_cap = 64 * 1024;
            let mut offset = 0usize;
            while offset < data.len() {
                let end = (offset + chunk_cap).min(data.len());
                let slice = &data[offset..end];
                let jbuf: Vec<i8> = slice.iter().map(|b| *b as i8).collect();
                let buffer = env.new_byte_array(jbuf.len() as i32)?;
                env.set_byte_array_region(&buffer, 0, &jbuf)?;
                env.call_method(
                    &stream,
                    "write",
                    "([BII)V",
                    &[
                        JValue::Object(&buffer),
                        JValue::Int(0),
                        JValue::Int(jbuf.len() as i32),
                    ],
                )?;
                offset = end;
            }
            env.call_method(&stream, "flush", "()V", &[])?;
            env.call_method(&stream, "close", "()V", &[])?;
            Ok(())
        })
    }

    fn notify(&self, title: &str, body: &str) -> CoreResult<()> {
        self.with_env(|env| {
            let sdk = env
                .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
                .i()?;
            let mgr = env
                .call_method(
                    self.activity(),
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&env.new_string("notification")?.into())],
                )?
                .l()?;

            if sdk >= 26 {
                let channel_id = env.new_string("zynova_general")?;
                // 幂等创建渠道
                let channel = env.new_object(
                    "android/app/NotificationChannel",
                    "(Ljava/lang/String;Ljava/lang/CharSequence;I)V",
                    &[
                        JValue::Object(&channel_id),
                        JValue::Object(&env.new_string("ZyNova Rust 通知")?.into()),
                        JValue::Int(3), // IMPORTANCE_DEFAULT
                    ],
                )?;
                env.call_method(
                    &mgr,
                    "createNotificationChannel",
                    "(Landroid/app/NotificationChannel;)V",
                    &[JValue::Object(&channel)],
                )?;
            }

            let info = env
                .call_method(
                    self.activity(),
                    "getApplicationInfo",
                    "()Landroid/content/ApplicationInfo;",
                    &[],
                )?
                .l()?;
            let icon = env.get_field(&info, "icon", "I")?.i()?;

            let builder = if sdk >= 26 {
                env.new_object(
                    "android/app/Notification$Builder",
                    "(Landroid/content/Context;Ljava/lang/String;)V",
                    &[
                        JValue::Object(self.activity()),
                        JValue::Object(&env.new_string("zynova_general")?.into()),
                    ],
                )?
            } else {
                env.new_object(
                    "android/app/Notification$Builder",
                    "(Landroid/content/Context;)V",
                    &[JValue::Object(self.activity())],
                )?
            };
            env.call_method(
                &builder,
                "setContentTitle",
                "(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;",
                &[JValue::Object(&env.new_string(title)?.into())],
            )?;
            env.call_method(
                &builder,
                "setContentText",
                "(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;",
                &[JValue::Object(&env.new_string(body)?.into())],
            )?;
            env.call_method(
                &builder,
                "setSmallIcon",
                "(I)Landroid/app/Notification$Builder;",
                &[JValue::Int(icon)],
            )?;
            let notification = env
                .call_method(&builder, "build", "()Landroid/app/Notification;", &[])?
                .l()?;
            env.call_method(
                &mgr,
                "notify",
                "(ILandroid/app/Notification;)V",
                &[JValue::Int(1001), JValue::Object(&notification)],
            )?;
            Ok(())
        })
    }

    fn open_url(&self, url: &str) -> CoreResult<()> {
        self.with_env(|env| {
            let action = env.new_string("android.intent.action.VIEW")?;
            let intent = env.new_object(
                "android/content/Intent",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )?;
            let uri = parse_uri(env, url)?;
            env.call_method(
                &intent,
                "setData",
                "(Landroid/net/Uri;)Landroid/content/Intent;",
                &[JValue::Object(&uri)],
            )?;
            env.call_method(
                self.activity(),
                "startActivity",
                "(Landroid/content/Intent;)V",
                &[JValue::Object(&intent)],
            )?;
            Ok(())
        })
        .map_err(|e| CoreError::platform(format!("无法打开链接（可能没有浏览器）: {e}")))
    }

    fn toast(&self, message: &str) -> CoreResult<()> {
        self.with_env(|env| {
            let text = env.new_string(message)?;
            let toast = env
                .call_static_method(
                    "android/widget/Toast",
                    "makeText",
                    "(Landroid/content/Context;Ljava/lang/CharSequence;I)Landroid/widget/Toast;",
                    &[
                        JValue::Object(self.activity()),
                        JValue::Object(&text),
                        JValue::Int(0), // LENGTH_SHORT
                    ],
                )?
                .l()?;
            env.call_method(&toast, "show", "()V", &[])?;
            Ok(())
        })
    }

    fn name(&self) -> &'static str {
        "android"
    }

    fn public_games_dir(&self) -> Option<PathBuf> {
        // 有「所有文件访问」权限：/storage/emulated/0/ZyNovaRust（本项目独立的公共游戏目录，
        // 不与上游原版 ZyNova 的 /ZyNova 共用文件夹）。
        // 没有权限：返回 None，退回私有目录 base/games（仍可浏览，装/启动前会要求授权）。
        let granted = self
            .with_env(|env| {
                let sdk = env
                    .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
                    .i()?;
                if sdk < 30 {
                    return Ok(true);
                }
                env.call_static_method(
                    "android/os/Environment",
                    "isExternalStorageManager",
                    "()Z",
                    &[],
                )?
                .z()
            })
            .unwrap_or(false);
        if !granted {
            return None;
        }
        let base = self
            .with_env(|env| {
                let dir = env
                    .call_static_method(
                        "android/os/Environment",
                        "getExternalStorageDirectory",
                        "()Ljava/io/File;",
                        &[],
                    )?
                    .l()?;
                let path = env
                    .call_method(&dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?
                    .l()?;
                let jstr: JString = path.into();
                let text = env.get_string(&jstr)?.to_string_lossy().into_owned();
                Ok(text)
            })
            .ok()?;
        if base.is_empty() {
            return None;
        }
        Some(PathBuf::from(base).join("ZyNovaRust"))
    }

    fn ensure_external_storage(&self) -> CoreResult<()> {
        let granted = self
            .with_env(|env| {
                let sdk = env
                    .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
                    .i()?;
                if sdk < 30 {
                    return Ok(true);
                }
                env.call_static_method(
                    "android/os/Environment",
                    "isExternalStorageManager",
                    "()Z",
                    &[],
                )?
                .z()
            })
            .map_err(|e| CoreError::platform(format!("检查存储权限失败: {e}")))?;
        if granted {
            return Ok(());
        }
        // 通过 Kotlin 桥在主线程打开授权页（带备用 intent），失败只提示不崩溃。
        let opened = self.with_env(|env| {
            env.call_static_method(
                "com/movtery/zalithlauncher/bridge/ZynovaBridge",
                "openStorageSettings",
                "(Landroid/content/Context;)V",
                &[JValue::Object(self.activity())],
            )?;
            Ok(())
        });
        if let Err(e) = opened {
            return Err(CoreError::platform(format!(
                "需要「所有文件访问权限」，请到系统设置 → 应用 → 特殊应用权限中授予（{e}）"
            )));
        }
        Err(CoreError::platform(
            "需要「所有文件访问权限」：请在打开的页面中允许后返回重试",
        ))
    }

    fn launch_game(
        &self,
        games_dir: &str,
        version: &str,
        username: &str,
        uuid: &str,
    ) -> CoreResult<()> {
        self.ensure_external_storage()?;
        self.with_env(|env| {
            let jdir: JObject = env.new_string(games_dir)?.into();
            let jver: JObject = env.new_string(version)?.into();
            let juser: JObject = env.new_string(username)?.into();
            let juuid: JObject = env.new_string(uuid)?.into();
            let result = env.call_static_method(
                "com/movtery/zalithlauncher/bridge/ZynovaBridge",
                "launchGame",
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z",
                &[
                    JValue::Object(self.activity()),
                    JValue::Object(&jdir),
                    JValue::Object(&jver),
                    JValue::Object(&juser),
                    JValue::Object(&juuid),
                ],
            )?;
            let _ = result.z();
            Ok(())
        })
        .map_err(|e| CoreError::platform(format!("调用启动引擎失败: {e}")))
    }
}

fn parse_uri<'local>(
    env: &mut JNIEnv<'local>,
    uri: &str,
) -> jni::errors::Result<jni::objects::JObject<'local>> {
    let s = env.new_string(uri)?;
    env.call_static_method(
        "android/net/Uri",
        "parse",
        "(Ljava/lang/String;)Landroid/net/Uri;",
        &[JValue::Object(&s)],
    )?
    .l()
}

/// 平台注册入口（zynova-android 启动时调用）。
pub fn register(vm: JavaVM, activity: GlobalRef) {
    crate::set_platform(Arc::new(AndroidPlatform::new(vm, activity)));
}
