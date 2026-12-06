"""Package an unchanged verified upstream RustDesk portable alongside Qingzhou."""
import argparse
import hashlib
from pathlib import Path
import zipfile

ROOT = Path(__file__).resolve().parents[2]
TAG = '1.5.3'
COMMIT = '95cca3f661f635b3cc85c04935fe8d96d8f432ef'
SHA256 = '523ba0efbf62a21739961b62c7daaffb44d3da86139c546b364fd4e1333ed249'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('qingzhou', type=Path)
    parser.add_argument('rustdesk', type=Path)
    parser.add_argument('upstream_license', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    engine = args.rustdesk.read_bytes()
    if hashlib.sha256(engine).hexdigest() != SHA256:
        parser.error('RustDesk does not match the official 1.5.3 x64 release')
    license_text = args.upstream_license.read_text(encoding='utf-8')
    if 'GNU AFFERO GENERAL PUBLIC LICENSE' not in license_text:
        parser.error('Supply the upstream license from the pinned revision')
    guide = f'''轻舟远程与 RustDesk 双引擎便携包

解压整个目录。使用轻舟设备 ID，请打开 qingzhou-native.exe。
使用 RustDesk 设备 ID，请在轻舟「设置 → RustDesk 协议」中输入 ID，再点击连接。或直接打开本目录的 RustDesk。对端也需要运行对应协议。

RustDesk 为独立的上游客户端，运行在自己的进程中。轻舟只在用户点击后启动它，只传用户输入的数字设备 ID，不传轻舟密码，也不更改 RustDesk 的登录或服务器设置。已安装的 RustDesk 优先。公共服务的可用性和使用条款以上游为准。

此目录的 rustdesk-{TAG}-x86_64.exe 来自上游发布，保持原样。
上游：https://github.com/rustdesk/rustdesk/releases/tag/{TAG}
对应源码：https://github.com/rustdesk/rustdesk/tree/{COMMIT}
获取含子模块的源码：git clone --recursive --branch {TAG} https://github.com/rustdesk/rustdesk.git
构建说明：https://github.com/rustdesk/rustdesk/blob/{COMMIT}/README.md
SHA-256：{SHA256}
原版 RustDesk 的许可和版权声明见 RustDesk-LICENSE.txt 及上述版本的源码。
'''
    with zipfile.ZipFile(args.output, 'w', zipfile.ZIP_DEFLATED, compresslevel=5) as z:
        z.write(args.qingzhou, 'qingzhou-native.exe')
        z.writestr(f'rustdesk-{TAG}-x86_64.exe', engine)
        z.write(args.upstream_license, 'RustDesk-LICENSE.txt')
        z.write(ROOT / 'LICENSE', 'Qingzhou-LICENSE.txt')
        z.writestr('使用说明.txt', guide.encode('utf-8-sig'))
    with zipfile.ZipFile(args.output) as z:
        if z.testzip() or z.read('qingzhou-native.exe') != args.qingzhou.read_bytes():
            raise RuntimeError('Portable bundle validation failed')
        if hashlib.sha256(z.read(f'rustdesk-{TAG}-x86_64.exe')).hexdigest() != SHA256:
            raise RuntimeError('Upstream binary validation failed')


if __name__ == '__main__':
    main()
