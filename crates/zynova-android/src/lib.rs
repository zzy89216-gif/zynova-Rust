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
