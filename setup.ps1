# KeyCounter - 環境構築 & ビルドスクリプト
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$ErrorActionPreference = "Stop"

$ProjectDir = $PSScriptRoot
$RustupInit = "$env:TEMP\rustup-init.exe"
$CargoEnv   = "$env:USERPROFILE\.cargo\env"
$ExeOutput  = "$ProjectDir\target\release\KeyCounter.exe"
$Desktop    = "$env:USERPROFILE\Desktop\KeyCounter.exe"

Write-Host ""
Write-Host "========================================" -ForegroundColor Cyan
Write-Host "  KeyCounter - セットアップ" -ForegroundColor Cyan
Write-Host "========================================" -ForegroundColor Cyan
Write-Host ""

# ===== Step 1: Rust インストール確認 =====
Write-Host "[1/4] Rust の確認..." -ForegroundColor Yellow

$cargoExe = "$env:USERPROFILE\.cargo\bin\cargo.exe"
$needInstall = -not (Test-Path $cargoExe)

if ($needInstall) {
    Write-Host "      Rust が見つかりません。インストールします..." -ForegroundColor Magenta

    Write-Host "      rustup-init.exe をダウンロード中..."
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -Uri "https://win.rustup.rs/x86_64" `
                      -OutFile $RustupInit -UseBasicParsing

    Write-Host "      Rust をサイレントインストール中 (数分かかります)..."
    $proc = Start-Process -FilePath $RustupInit `
        -ArgumentList "--quiet", "-y", "--default-toolchain", "stable", `
                      "--default-host", "x86_64-pc-windows-msvc" `
        -Wait -PassThru -NoNewWindow
    if ($proc.ExitCode -ne 0) {
        throw "rustup-init.exe が失敗しました (ExitCode=$($proc.ExitCode))"
    }

    Remove-Item $RustupInit -Force -ErrorAction SilentlyContinue
    Write-Host "      Rust インストール完了!" -ForegroundColor Green
} else {
    $ver = & $cargoExe --version 2>&1
    Write-Host "      OK: $ver" -ForegroundColor Green
}

# PATH に Cargo を追加 (このセッション用)
$env:PATH = "$env:USERPROFILE\.cargo\bin;" + $env:PATH

# ===== Step 2: ターゲット確認 =====
Write-Host ""
Write-Host "[2/4] ツールチェーン確認..." -ForegroundColor Yellow
& "$cargoExe" --version
& "$env:USERPROFILE\.cargo\bin\rustc.exe" --version

# ===== Step 3: ビルド =====
Write-Host ""
Write-Host "[3/4] ビルド中... (初回は依存クレートのDLで5〜10分かかります)" -ForegroundColor Yellow
Set-Location $ProjectDir

$buildProc = Start-Process -FilePath "$cargoExe" `
    -ArgumentList "build", "--release" `
    -Wait -PassThru -NoNewWindow
if ($buildProc.ExitCode -ne 0) {
    Write-Host ""
    Write-Host "ビルドに失敗しました。上のエラーを確認してください。" -ForegroundColor Red
    Read-Host "Enterで終了"
    exit 1
}

# ===== Step 4: デスクトップへコピー =====
Write-Host ""
Write-Host "[4/4] デスクトップへコピー..." -ForegroundColor Yellow
Copy-Item $ExeOutput $Desktop -Force
Write-Host ""
Write-Host "========================================" -ForegroundColor Green
Write-Host "  完了!" -ForegroundColor Green
Write-Host "========================================" -ForegroundColor Green
Write-Host ""
Write-Host "  EXE: $Desktop" -ForegroundColor White
Write-Host ""
Write-Host "  KeyCounter.exe をダブルクリックして起動してください。" -ForegroundColor Cyan
Write-Host "  タスクバーのトレイ左に ⌨ 🖱 ⇅ カウンターが表示されます。" -ForegroundColor Cyan
Write-Host ""

$launch = Read-Host "今すぐ起動しますか？ (y/N)"
if ($launch -match "^[yY]") {
    Start-Process $Desktop
}
