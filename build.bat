@echo off
chcp 65001 > nul
echo ========================================
echo  KeyCounter ビルドスクリプト
echo ========================================

:: Rust インストール確認
where rustup >nul 2>&1
if %errorlevel% neq 0 (
    echo [1/3] Rust が見つかりません。インストールします...
    echo      ブラウザで rustup-init.exe をダウンロードします。
    echo      インストール後、もう一度このスクリプトを実行してください。
    start https://win.rustup.rs/x86_64
    pause
    exit /b 1
)

echo [1/3] Rust OK
call "%USERPROFILE%\.cargo\env" 2>nul

:: ターゲット確認
rustup target add x86_64-pc-windows-msvc >nul 2>&1

:: ビルド
echo [2/3] ビルド中... (初回は数分かかります)
cd /d "%~dp0"
cargo build --release

if %errorlevel% neq 0 (
    echo.
    echo ビルド失敗。エラーを確認してください。
    pause
    exit /b 1
)

echo [3/3] 完了!
echo.
echo EXE: %~dp0target\release\KeyCounter.exe
echo.

:: EXE をデスクトップにコピー
copy /y "%~dp0target\release\KeyCounter.exe" "%USERPROFILE%\Desktop\KeyCounter.exe" >nul
echo デスクトップに KeyCounter.exe をコピーしました。
echo.
pause
