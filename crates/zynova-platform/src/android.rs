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

    /// 取 Activity 的某个方法返回的字符串。
    fn activity_string(&self, method: &str, sig: &str) -> CoreResult<String> {
        self.with_env(|env| {
            let obj = env.call_method(self.activity(), method, sig, &[])?.l()?;
            let s = env.call_method(&obj, "getAbsolutePath", "()Ljava/lang/String;", &[])?;
            let jstr: JString = s.l()?.into();
            let text = env.get_string(&jstr)?.to_string_lossy().into_owned();
            Ok(text)
        })
    }
}

fn jni_err(context: &'static str) -> impl Fn(jni::errors::Error) -> CoreError {
    move |e| CoreError::platform(format!("{context}: {e}"))
}

impl Platform for AndroidPlatform {
    fn app_base_dir(&self) -> CoreResult<PathBuf> {
        let path =
            self.activity_string("getExternalFilesDir", "(Ljava/lang/String;)Ljava/io/File;")?;
        if path.is_empty() {
            return Err(CoreError::platform(
                "外部存储不可用（getExternalFilesDir 返回空）",
            ));
        }
        Ok(PathBuf::from(path))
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
                        JValue::Object(&env.new_string("ZyNova 通知")?.into()),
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
        // 有「所有文件访问」权限：/storage/emulated/0/ZyNova/.Minecraft（与上游共享）
        // 没有权限：退回应用私有目录 <external>/files/.Minecraft（仍可安装/启动）
        let info = self.with_env(|env| {
            let sdk = env
                .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
                .i()?;
            let granted = if sdk < 30 {
                true
            } else {
                env.call_static_method(
                    "android/os/Environment",
                    "isExternalStorageManager",
                    "()Z",
                    &[],
                )?
                .z()?
            };
            if granted {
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
                Ok(Some((
                    env.get_string(&jstr)?.to_string_lossy().into_owned(),
                    "ZyNova/.Minecraft",
                )))
            } else {
                let dir = env
                    .call_method(
                        self.activity(),
                        "getExternalFilesDir",
                        "(Ljava/lang/String;)Ljava/io/File;",
                        &[JValue::Object(&JObject::null())],
                    )?
                    .l()?;
                if dir.is_null() {
                    return Ok(None);
                }
                let path = env
                    .call_method(&dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?
                    .l()?;
                let jstr: JString = path.into();
                Ok(Some((
                    env.get_string(&jstr)?.to_string_lossy().into_owned(),
                    ".Minecraft",
                )))
            }
        });
        let Some(Some((base, rel))) = info.ok() else {
            return None;
        };
        if base.is_empty() {
            return None;
        }
        let mut p = PathBuf::from(base);
        for part in rel.split('/') {
            p.push(part);
        }
        Some(p)
    }

    fn ensure_external_storage(&self) -> CoreResult<()> {
        let result = self.with_env(|env| {
            let sdk = env
                .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
                .i()?;
            if sdk < 30 {
                return Ok(true);
            }
            let ok = env
                .call_static_method(
                    "android/os/Environment",
                    "isExternalStorageManager",
                    "()Z",
                    &[],
                )?
                .z()?;
            if ok {
                return Ok(true);
            }
            // 引导授权「所有文件访问」
            let action =
                env.new_string("android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION")?;
            let intent = env.new_object(
                "android/content/Intent",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )?;
            let pkg = env
                .call_method(
                    self.activity(),
                    "getPackageName",
                    "()Ljava/lang/String;",
                    &[],
                )?
                .l()?;
            let pkg_str: JString = pkg.into();
            let pkg_text = env.get_string(&pkg_str)?.to_string_lossy().into_owned();
            let uri = parse_uri(env, &format!("package:{pkg_text}"))?;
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
            Ok(false)
        });
        match result {
            Ok(true) => Ok(()),
            Ok(false) => Err(CoreError::platform(
                "需要「所有文件访问权限」：请在打开的页面中允许后返回重试",
            )),
            Err(e) => Err(CoreError::platform(format!("检查存储权限失败: {e}"))),
        }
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
