#!/usr/bin/env python3
"""Android 交付物的静态校验。

这台机器没有真机也没有模拟器，Kotlin 行为没法点着验。但**能验的部分必须验**，
而且这些恰恰是最容易悄悄坏掉的地方：

1. Kotlin `external fun` 与 .so 里的 `Java_*` 符号必须一一对应
   —— 少一个，运行时就是 UnsatisfiedLinkError，而构建完全不会报错；
2. 三个 ABI 的 .so 必须都在 APK 里，且架构正确
   —— 少一个，对应机型装上就闪退；
3. APK 里的权限、组件（自启 Receiver / 前台服务）必须齐
   —— 少了自启就是摆设。

用法：python3 scripts/android-check.py
"""
import os
import re
import shutil
import subprocess
import sys
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
AND = os.path.join(ROOT, "client/android")
BRIDGE = os.path.join(AND, "app/src/main/java/com/qingzhou/remote/core/NativeBridge.kt")
JNI = os.path.join(AND, "app/src/main/jniLibs")
APK_DIR = os.path.join(AND, "app/build/outputs/apk")
NM = os.environ.get("LLVM_NM") or shutil.which("llvm-nm") or "/tmp/android-sdk/ndk/26.1.10909125/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-nm"
AAPT = os.environ.get("AAPT2") or shutil.which("aapt2") or "/tmp/android-sdk/build-tools/34.0.0/aapt2"

ABIS = {
    "arm64-v8a": "aarch64",
    "armeabi-v7a": "ARM",
    "x86_64": "x86-64",
}

RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append((name, ok, detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


def kotlin_externals():
    src = open(BRIDGE, encoding="utf-8").read()
    return sorted(set(re.findall(r"external fun (\w+)\(", src)))


def so_symbols(path):
    out = subprocess.run([NM, "-D", "--defined-only", path], capture_output=True, text=True).stdout
    names = []
    for line in out.splitlines():
        parts = line.split()
        if parts and parts[-1].startswith("Java_"):
            names.append(parts[-1])
    return sorted(names)


def main():
    kt = kotlin_externals()
    check("Kotlin 声明了 native 方法", len(kt) >= 10, f"{len(kt)} 个")

    for abi, arch in ABIS.items():
        so = os.path.join(JNI, abi, "libqz_android_core.so")
        if not os.path.exists(so):
            check(f"{abi} 的 .so 存在", False, "还没编译，先跑 build-android.sh --lib-only")
            continue
        f = subprocess.run(["file", "-b", so], capture_output=True, text=True).stdout
        check(f"{abi} 架构正确", arch in f, f.strip()[:60])

        syms = so_symbols(so)
        short = {s.rsplit("_", 1)[-1] for s in syms}
        missing = [m for m in kt if m not in short]
        check(f"{abi} JNI 符号齐全", not missing, f"缺：{missing}" if missing else f"{len(syms)} 个")

    # APK
    apks = []
    for base, _, files in os.walk(APK_DIR):
        for fn in files:
            if fn.endswith(".apk"):
                apks.append(os.path.join(base, fn))
    if not apks:
        check("APK 已生成", False, "跑 ./gradlew assembleDebug")
        return summary()

    apk = max(apks, key=os.path.getmtime)
    check("APK 已生成", True, os.path.basename(apk))

    with zipfile.ZipFile(apk) as z:
        names = z.namelist()
        for abi in ABIS:
            lib = f"lib/{abi}/libqz_android_core.so"
            check(f"APK 内含 {abi} 的 .so", lib in names,
                  f"{z.getinfo(lib).file_size // 1024} KB" if lib in names else "")
        check("APK 含 dex", any(n.endswith(".dex") for n in names))

    if os.path.exists(AAPT):
        bad = subprocess.run([AAPT, "dump", "badging", apk], capture_output=True, text=True).stdout
        for perm in ["INTERNET", "RECEIVE_BOOT_COMPLETED", "FOREGROUND_SERVICE"]:
            check(f"权限 {perm}", perm in bad)
        check("声明了启动 Activity", "launchable-activity" in bad)
        check("minSdk 26 / targetSdk 34",
              "sdkVersion:'26'" in bad and "targetSdkVersion:'34'" in bad)
    else:
        check("aapt2 可用", False, AAPT)

    # 自启关键：Receiver 与 Service 必须在清单里
    man = open(os.path.join(AND, "app/src/main/AndroidManifest.xml"), encoding="utf-8").read()
    check("清单含 BootReceiver", "BootReceiver" in man)
    check("BootReceiver 默认禁用（等用户开）", 'android:enabled="false"' in man)
    check("清单含前台服务", "KeepAliveService" in man)
    check("前台服务类型声明", "foregroundServiceType" in man)

    # 收到的文件放在 App 私有外部目录，交给系统应用打开必须走 FileProvider。
    # 少了 provider 声明，运行时会抛 IllegalArgumentException（authority 找不到），
    # 而这同样不会在构建期报错。
    check("清单声明 FileProvider", "FileProvider" in man and "FILE_PROVIDER_PATHS" in man)
    paths = os.path.join(AND, "app/src/main/res/xml/file_paths.xml")
    paths_ok = os.path.exists(paths)
    check("file_paths.xml 存在", paths_ok)
    if paths_ok:
        px = open(paths, encoding="utf-8").read()
        check("file_paths 覆盖外部私有目录", "external-files-path" in px)

    # 安卓收文件必须落系统「下载」，而不是只躺在 App 私有目录里。
    # Android 10+ 分区存储下直接写路径会失败（EACCES），必须走 MediaStore；
    # 这条路径错了不会在构建期报错，只会运行时静默失败，所以在这里盯住。
    dl = os.path.join(AND, "app/src/main/java/com/qingzhou/remote/core/Downloads.kt")
    dl_ok = os.path.exists(dl)
    check("Downloads.kt 存在", dl_ok)
    if dl_ok:
        d = open(dl, encoding="utf-8").read()
        check("走 MediaStore 写公共下载", "MediaStore.Downloads.EXTERNAL_CONTENT_URI" in d)
        check("声明 RELATIVE_PATH=Downloads", "DIRECTORY_DOWNLOADS" in d)
        check("用 IS_PENDING 避免半个文件可见", "IS_PENDING" in d)
        check("旧版本走公共目录兜底", "getExternalStoragePublicDirectory" in d)
        check("有 MIME 推断", "fun guessMime" in d)
    app = open(os.path.join(AND, "app/src/main/java/com/qingzhou/remote/ui/App.kt"), encoding="utf-8").read()
    check("收完调用 Downloads.saveToPublic", "saveToPublic(" in app)

    # 本轮：画面黑边、假成功、控制完善、假直连自动切中继。
    # 这些都是「构建能过、运行时才暴露」的问题，靠静态护栏钉住根因。
    rv = open(os.path.join(AND, "app/src/main/java/com/qingzhou/remote/ui/RemoteView.kt"), encoding="utf-8").read()
    ui_dir = os.path.join(AND, "app/src/main/java/com/qingzhou/remote/ui")
    canvas = open(os.path.join(ui_dir, "RemoteCanvasView.kt"), encoding="utf-8").read()
    surface = open(os.path.join(ui_dir, "H264SurfaceView.kt"), encoding="utf-8").read()
    session = open(os.path.join(ui_dir, "SessionScreen.kt"), encoding="utf-8").read()
    check("RemoteView 有 FILL/FIT 显示模式（消黑边）", "enum class FitMode" in rv and "FILL" in rv)
    check("onDraw 走统一 transform（坐标不再两套算法）", canvas.count("val t = transform(bmp)") >= 2)
    check("触控板语义：移动不误触左键", "touching = true" in canvas and "moved = true" in canvas and "if (!moved)" in canvas and "if (touching && !moved)" in surface)
    check("有滚轮手势", "scroll(" in rv)
    check("外部可触发右键/滚轮（控制板用）", "fun clickButton" in rv and "fun scroll" in rv)
    check("控制板 UI 已挂到会话页", "if (showPad)" in session and "view?.clickButton(1)" in session and "view?.scroll(1)" in session)
    check("显示模式切换入口存在", "cycleFitMode()" in session and "canvas.cycleFitMode()" in rv and "surface.cycleFitMode()" in rv)

    core = open(os.path.join(ROOT, "client/android-core/src/lib.rs"), encoding="utf-8").read()
    check("首帧到达才报 connected（不假成功）", "announced_connected" in core and "if frames > 0" in core)
    check("首帧超时字段存在", "first_frame_deadline" in core)
    check("假直连超时后自动切中继", "viewer_is_direct" in core and "RelayRequest" in core)
    check("直连/中继分别标记", "open_viewer(conn, true, codec)" in core and "open_viewer(conn, false, codec)" in core)

    return summary()


def summary():
    print()
    bad = [r for r in RESULTS if not r[1]]
    for n, ok, d in RESULTS:
        if not ok:
            print(f"  未通过：{n} {d}")
    print(f"总结果：{'PASS' if not bad else 'FAIL'}  ({len(RESULTS)-len(bad)}/{len(RESULTS)})")
    return 0 if not bad else 1


if __name__ == "__main__":
    sys.exit(main())
