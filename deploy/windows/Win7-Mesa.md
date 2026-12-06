# Win7 SP1 x64 可选 Mesa 软件渲染

如果第二代 Intel HD 的原生驱动无法运行轻舟图形自测，可以单独复制一份 beta.2 Win7 x64 客户端，让 Mesa 的 llvmpipe 用 CPU 绘制界面。先用原版运行一次 Win7-Graphics-Test.cmd，保存报告作为对照。

## 在自己的用户目录试用

1. 从下方发行页下载 **mesa3d-25.1.5-release-msvc.7z**（63,828,539 字节）。在下载目录打开 cmd，运行以下命令。只有输出与给定 SHA-256 完全一致时才解压。[社区维护者发行页](https://github.com/pal1000/mesa-dist-win/releases/tag/25.1.5) · [GitHub 资产元数据](https://api.github.com/repos/pal1000/mesa-dist-win/releases/assets/272326822)

   ~~~bat
   certutil -hashfile mesa3d-25.1.5-release-msvc.7z SHA256
   ~~~

   SHA-256 为 `607eee32b60396b8ed75494d0635034f270a0d42c66d52c1d9ce46c33296b894`。

2. 新建 `%LOCALAPPDATA%\Qingzhou-Mesa-Test`，把轻舟 Win7 x64 测试包解压到这里，再从已核验的 Mesa 压缩包的 x64 目录复制 **opengl32.dll** 和 **libgallium_wgl.dll**，与 qingzhou-native.exe 放在同一层。所有文件操作均在当前用户目录，只需普通用户权限。跳过压缩包中的系统部署脚本。
3. 打开新的 cmd，执行以下命令。设置只作用于这个命令窗口及其启动的程序。

   ~~~bat
   cd /d "%LOCALAPPDATA%\Qingzhou-Mesa-Test"
   set "GALLIUM_DRIVER=llvmpipe"
   call Win7-Graphics-Test.cmd
   ~~~

4. 查看 `%TEMP%\Qingzhou-Win7-Graphics.txt`。检查 renderer 包含 `llvmpipe`、左红右绿的像素回读为 `pass=true`、自测报告 `GRAPHICS_SELFTEST_OK` 且退出码为 0。可从同一命令窗口运行 `qingzhou-native.exe` 体验界面。退出轻舟并关闭命令窗口后，从原位置启动即可恢复原生驱动。测试目录可整目录移除。

如果报告仍显示 Intel、AMD 或 GDI Generic，先核对报告是否来自刚运行的测试，以及两个 x64 DLL 是否与正在测试的可执行文件位于同一目录。如果程序在写入报告前退出，测试包中的 Win7-Startup-Report.cmd 可以读取本机的应用错误记录。

## 已验证的范围

在 Windows 10 22H2（19045）、Core i5-4590 的本机桌面，用上述两个 DLL 和 beta.2 Win7 x64 测试程序运行了三次 egui 帧缓冲自测。三次均显示 `llvmpipe (LLVM 20.1.8, 256 bits)`，回读左侧 `FF0000FF`、右侧 `00FF00FF`，退出码均为 0。

| 运行方式 | 实际 OpenGL | egui 着色器 |
| --- | --- | --- |
| 自动选择 | 4.5 Core | GLSL 140 |
| 请求桌面兼容上下文 | 4.5 Compatibility | GLSL 140 |
| 请求兼容上下文，测试时限制 Mesa 报告 GL 2.1 / GLSL 1.20 | 2.1 | GLSL 120 |

目标 Win7 SP1 x64、Pentium G640 / 第二代 Intel HD 的界面启动、远控帧率和 CPU 占用仍待实机测量。

## 来源与适用范围

25.1.5 发行说明明确保留 Windows 7 / Server 2008 R2 支持。此处选用包内的 x64 版本。Win7 SP1 x64 上仍需轻舟所要求的 Universal C Runtime。请保留固定版本，上游记录过后续部分 MSVC 包因引入 Windows 8 API `CreateFile2` 而无法在 Win7 启动。[发行说明](https://github.com/pal1000/mesa-dist-win/releases/tag/25.1.5) · [上游问题 #233](https://github.com/pal1000/mesa-dist-win/issues/233) · [包内容与驱动选择](https://github.com/pal1000/mesa-dist-win/blob/25.1.5/readme.md)

此方案由用户从原发行页取包。打包工具采用 MIT。Mesa 核心采用 MIT，具体组件另有许可证。构建中使用的 LLVM 20.1.8 采用 Apache-2.0 with LLVM Exceptions。另行分发二进制时须核对所含组件并随附相应版权和许可文本。[打包工具许可证](https://github.com/pal1000/mesa-dist-win/blob/25.1.5/LICENSE) · [Mesa 许可证](https://docs.mesa3d.org/license.html) · [构建组件版本](https://github.com/pal1000/mesa-dist-win/blob/25.1.5/buildinfo/msvc.txt) · [LLVM 许可证](https://github.com/llvm/llvm-project/blob/llvmorg-20.1.8/llvm/LICENSE.TXT)
