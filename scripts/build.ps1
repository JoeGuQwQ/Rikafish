$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$oldFlags = $env:RUSTFLAGS
Push-Location $root
try {
    $cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
    if (-not $cargo) { $cargo = Join-Path $HOME '.cargo\bin\cargo.exe' }
    $env:RUSTFLAGS = "$oldFlags -C target-cpu=native".Trim()
    & $cargo build --locked --release --target-dir "$root\target"
    if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed' }
    Copy-Item -Force 'target\release\rikafish.exe' 'Rikafish.exe'
    Write-Output "Built $root\Rikafish.exe (native CPU)"
} finally {
    $env:RUSTFLAGS = $oldFlags
    Pop-Location
}
