@echo off
chcp 65001 >nul
cd /d "%~dp0"

where cargo >nul 2>nul || (
    if exist "%USERPROFILE%\.cargo\bin\cargo.exe" (
        set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
    ) else (
        echo 未检测到 Rust 工具链（cargo），请先安装 rustup（stable-x86_64-pc-windows-msvc）。
        pause
        exit /b 1
    )
)

echo [1/2] 运行单元测试...
cargo test
if errorlevel 1 (
    echo.
    echo 单元测试未通过。
    pause
    exit /b 1
)

echo [2/2] 编译 Release 单文件...
cargo build --release
if errorlevel 1 (
    echo.
    echo 编译失败。
    pause
    exit /b 1
)

copy /y "target\release\LeagueAutoAccept.exe" "LeagueAutoAccept.exe" >nul
echo.
echo 完成: LeagueAutoAccept.exe
pause
