#!/usr/bin/env python3
"""校验打包出来的 FlowSight VSIX 内容。

用法：
    python scripts/verify-vsix.py <vsix 路径> <平台目录名，如 linux-x64 / win32-x64>

断言：
  * 扩展宿主 out/extension.js、webview media/assets/index.js、package.json 存在；
  * 本平台引擎 extension/bin/<plat>/flowsightd[.exe] 存在；
  * 不包含其它平台的 extension/bin/<other>/... 引擎（避免跨平台包装错）。
"""

from __future__ import annotations

import sys
import zipfile

BASE_REQUIRED = (
    "extension/package.json",
    "extension/out/extension.js",
    "extension/media/assets/index.js",
)


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print("usage: verify-vsix.py <vsix> <plat-arch>", file=sys.stderr)
        return 2

    vsix, plat = argv[1], argv[2]
    exe = "flowsightd.exe" if plat.startswith("win32") else "flowsightd"

    try:
        with zipfile.ZipFile(vsix) as zf:
            names = set(zf.namelist())
    except (OSError, zipfile.BadZipFile) as exc:
        print(f"cannot read {vsix}: {exc}", file=sys.stderr)
        return 1

    required = BASE_REQUIRED + (f"extension/bin/{plat}/{exe}",)
    missing = [item for item in required if item not in names]
    foreign = sorted(
        name
        for name in names
        if name.startswith("extension/bin/") and not name.startswith(f"extension/bin/{plat}/")
    )

    print(f"VSIX: {vsix}")
    print(f"entries: {len(names)}")
    for item in required:
        print(f"  {'ok  ' if item in names else 'MISS'}  {item}")

    if foreign:
        print(f"foreign platform binaries: {foreign}", file=sys.stderr)
    if missing or foreign:
        return 1

    print("verify OK")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
