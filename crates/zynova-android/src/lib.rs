//! ZyNova Rust 的 Android 入口。
//!
//! 由 cargo-apk 打包为 APK（NativeActivity）。启动顺序：
//! 1. 取出 JVM 与 Activity 引用，注册平台桥（路径 / SAF / 通知）；
//! 2. 初始化 Slint 安卓后端；
//! 3. 进入应用主流程（与桌面共用 zynova_app::run）。

#[cfg(target_os = "android")]
use slint::android::android_activity::AndroidApp;

/// Android 入口（NativeActivity 会自动调用）。
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: AndroidApp) {
    // panic 钩子：panic 信息写 logcat（此时 tracing 还没初始化）。
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        eprintln!("ZYNOVA-RUST PANIC: {info}");
        default_hook(info);
    }));

    // 1) 在 Slint 接管前先取出 JVM / Activity，注册平台桥。
    // android-activity 0.6 通过裸指针暴露（两者都是 JNI 全局引用，不能 Drop）：
    //   vm_as_ptr -> JavaVM，activity_as_ptr -> Activity。
    let Some(vm) = (unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }).ok() else {
        eprintln!("ZYNOVA: 无法获取 JVM");
        return;
    };
    let activity_obj = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
    let Ok(mut env) = vm.attach_current_thread_permanently() else {
        eprintln!("ZYNOVA: 无法附着 JVM 线程");
        return;
    };
    let Ok(activity_ref) = env.new_global_ref(&activity_obj) else {
        eprintln!("ZYNOVA: 无法创建 Activity 全局引用");
        return;
    };
    zynova_platform::android::register(vm, activity_ref);

    // 应用私有目录 → Paths；有「所有文件访问」权限时游戏根目录走公共存储
    // /storage/emulated/0/zynova-Rust（本项目独立目录，不与上游共用文件夹）。
    let base = match zynova_platform::current().app_base_dir() {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("ZYNOVA: 获取应用目录失败（走默认路径）: {e}");
            None
        }
    };
    if let Err(e) = zynova_app::init_paths(base) {
        eprintln!("ZYNOVA: 初始化应用目录失败: {e}");
        return;
    }
    // 首次启动引导授予「所有文件访问」权限（写入公共游戏目录需要）
    let _ = zynova_platform::current().ensure_external_storage();

    // 2) Slint 安卓后端
    if let Err(e) = slint::android::init(app) {
        eprintln!("ZYNOVA: Slint Android 初始化失败: {e}");
        return;
    }

    // 3) 进入应用主流程
    zynova_app::run();
}

// ============================================================================
// Rust 底层服务 JNI 导出（架构反转 v0.2.0：上游 UI 直接调用 Rust 核心）
// ============================================================================

use std::sync::OnceLock;

static APP_JVM: OnceLock<jni::JavaVM> = OnceLock::new();

/// 上游应用启动时调用：保存 JVM，初始化底层目录（App 私有目录）。
#[no_mangle]
pub extern "system" fn Java_com_movtery_zalithlauncher_bridge_RustCore_nativeInit(
    env: jni::JNIEnv,
    _class: jni::objects::JClass,
    context: jni::objects::JObject,
) -> jni::sys::jboolean {
    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        jni_init_common(&env, &context)
    }))
    .unwrap_or(false);
    if ok {
        1
    } else {
        0
    }
}

fn jni_init_common(env: &jni::JNIEnv, context: &jni::objects::JObject) -> bool {
    // 保存 JVM（后续任意线程可 attach）
    let vm = match env.get_java_vm() {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("ZYNOVA-RUST: get_java_vm 失败: {e:?}");
            return false;
        }
    };
    let _ = APP_JVM.set(vm);

    // 取 App 私有目录作为 Rust 底层根目录（filesDir/files）
    let files_dir = (|| -> Option<String> {
        let f = env
            .call_method(context, "getFilesDir", "()Ljava/io/File;", &[])
            .ok()?
            .l()
            .ok()?;
        let s = env
            .call_method(&f, "getAbsolutePath", "()Ljava/lang/String;", &[])
            .ok()?
            .l()
            .ok()?;
        let jstr: jni::objects::JString = s.into();
        env.get_string(&jstr).ok().map(|x| x.to_string_lossy().into_owned())
    })()
    .flatten()
    .unwrap_or_default();

    if files_dir.is_empty() {
        eprintln!("ZYNOVA-RUST: 无法确定应用目录");
        return false;
    }

    // 初始化 Rust 路径体系（幂等：已初始化则复用）
    if zynova_core::Paths::global().is_none() {
        if let Err(e) = zynova_core::Paths::init(Some(std::path::PathBuf::from(files_dir))) {
            eprintln!("ZYNOVA-RUST: Paths 初始化失败: {e}");
            return false;
        }
    }
    eprintln!("ZYNOVA-RUST: 底层初始化完成");
    true
}

/// 返回 Rust 底层版本。
#[no_mangle]
pub extern "system" fn Java_com_movtery_zalithlauncher_bridge_RustCore_nativeVersion<
    'local,
>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JClass<'local>,
) -> jni::sys::jstring {
    env.new_string(concat!("zynova-rust/", env!("CARGO_PKG_VERSION")))
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
