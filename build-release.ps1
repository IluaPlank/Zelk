# Собирает релиз и упаковывает его в инсталлятор `Сборка\Zelk_mcp-setup.exe` по `installer\zelk.iss`.
# Запуск: powershell -ExecutionPolicy Bypass -File .\build-release.ps1

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$out = Join-Path $root "Сборка"

Push-Location $root
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "сборка workspace не прошла" }

    Push-Location (Join-Path $root "apps\desktop")
    try {
        if (-not (Test-Path "node_modules")) {
            npm ci
            if ($LASTEXITCODE -ne 0) { throw "установка зависимостей фронтенда не прошла" }
        }
        npm run build
        if ($LASTEXITCODE -ne 0) { throw "сборка фронтенда Desktop не прошла" }
        Push-Location "src-tauri"
        try {
            cargo build --release
            if ($LASTEXITCODE -ne 0) { throw "сборка Desktop не прошла" }
        } finally { Pop-Location }
    } finally { Pop-Location }

    $iscc = @(
        (Get-Command iscc -ErrorAction SilentlyContinue).Source,
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    ) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (-not $iscc) { throw "не найден ISCC.exe из Inno Setup 6" }

    & $iscc (Join-Path $root "installer\zelk.iss")
    if ($LASTEXITCODE -ne 0) { throw "сборка инсталлятора не прошла" }

    Write-Host ""
    Write-Host "Инсталлятор: $(Join-Path $out 'Zelk_mcp-setup.exe')"
} finally {
    Pop-Location
}
