# -*- mode: python ; coding: utf-8 -*-
# PyInstaller 打包配置：单文件、无控制台。构建命令见 build.bat。

from pathlib import Path

from PyInstaller.utils.hooks import get_package_paths

_, pillow_dir = get_package_paths('PIL')
# 卡片由程序绘制。PNG 用于 Pillow 的内置位图字体。
unused_image_plugins = [
    f'PIL.{path.stem}'
    for path in sorted(Path(pillow_dir).glob('*ImagePlugin.py'))
    if path.stem != 'PngImagePlugin'
]

a = Analysis(
    ['main.pyw'],
    pathex=[],
    binaries=[],
    datas=[],
    hiddenimports=[],
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=[
        # Win32 管理窗口，Pillow 负责绘制卡片。
        'numpy', 'scipy', 'pandas', 'matplotlib', 'IPython', 'pytest',
        'setuptools', 'distutils', 'pip', 'wheel', 'unittest', 'pydoc',
        'PyQt5', 'PyQt6', 'PySide2', 'PySide6', 'wx',
        'tkinter',
        'PIL.ImageCms', 'PIL.ImageMath', 'PIL.ImageQt', 'PIL.ImageShow',
        'PIL.ImageTk', 'PIL.ImageWin', 'PIL.JpegPresets', 'PIL.PdfParser',
    ] + unused_image_plugins,
    noarchive=False,
)

# Windows 10 and 11 load the system Universal CRT.
a.binaries = [
    entry for entry in a.binaries
    if entry[0].lower() != 'ucrtbase.dll'
    and not entry[0].lower().startswith('api-ms-win-crt-')
]

pyz = PYZ(a.pure)

exe = EXE(
    pyz,
    a.scripts,
    a.binaries,
    a.zipfiles,
    a.datas,
    [],
    name='LeagueAutoAccept',
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    runtime_tmpdir=None,
    console=False,        # 双击不弹黑框
    icon='icon.ico',      # 图标编译进 exe，资源管理器 / 任务栏都显示它
)
