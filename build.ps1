$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $toolchain = '+stable-x86_64-pc-windows-gnu'
    cargo $toolchain test --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo $toolchain build --release --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Get-Item .\target\release\focus-clock-tracking.exe | Select-Object FullName, Length
} finally {
    Pop-Location
}
