@echo off
chcp 65001 >nul
cd /d "%~dp0"

echo [1/2] 检查依赖...
python -c "import PIL, PyInstaller" 2>nul || (
    echo    缺少依赖，正在按 requirements.txt 安装...
    python -m pip install --quiet -r requirements.txt
)

echo [2/2] 打包中...
python -m PyInstaller --noconfirm --clean --distpath . app.spec
if errorlevel 1 (
    echo.
    echo 打包失败。
    pause
    exit /b 1
)

echo.
echo 完成: LeagueAutoAccept.exe
pause
