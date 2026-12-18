# Compila Relevo (Rust) en .\dist: Relevo.exe (bandeja + servidor) y Relevo.Medidor.exe (medidor).
#
# Requisitos: Rust (rustup). En Windows sin Visual Studio se usa el destino gnullvm con llvm-mingw:
#   rustup target add x86_64-pc-windows-gnullvm
#   $env:LLVM_MINGW = 'C:\ruta\llvm-mingw-...-ucrt-x86_64'   (carpeta que contiene bin\)
param([switch]$Test)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$dist = Join-Path $root 'dist'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

$target = $null
$llvm = $env:LLVM_MINGW
if (-not $llvm) { $llvm = Get-ChildItem "$env:LOCALAPPDATA\AndroidDev\llvm-mingw-x" -Directory -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName }
# Con llvm-mingw se usa el destino gnullvm; si no, el predeterminado de rustup (p. ej. MSVC con Visual Studio).
if ($llvm -and (Test-Path "$llvm\bin\x86_64-w64-mingw32-clang.exe")) {
    $target = 'x86_64-pc-windows-gnullvm'
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER = "$llvm\bin\x86_64-w64-mingw32-clang.exe"
    # Solo dlltool en el PATH (los scripts de compilacion siguen usando su propio enlazador).
    $tools = Join-Path $root 'target\llvm-tools'
    New-Item -ItemType Directory -Force $tools | Out-Null
    foreach ($f in 'llvm-dlltool.exe', 'libLLVM-*.dll', 'libc++.dll', 'libunwind.dll', 'libffi-8.dll', 'zlib1.dll', 'libzstd.dll') {
        Get-ChildItem "$llvm\bin\$f" -ErrorAction SilentlyContinue | Copy-Item -Destination $tools -Force
    }
    Copy-Item "$tools\llvm-dlltool.exe" "$tools\dlltool.exe" -Force
    $env:PATH = "$tools;$env:PATH"
}
$targetArgs = @(); $out = Join-Path $root 'target\release'
if ($target) { $targetArgs = @('--target', $target); $out = Join-Path $root "target\$target\release" }

if ($Test) {
    cargo test @targetArgs --all-targets
    if ($LASTEXITCODE -ne 0) { throw 'Fallaron las pruebas.' }
}
cargo build --release @targetArgs
if ($LASTEXITCODE -ne 0) { throw 'Fallo la compilacion.' }

# Si la app esta abierta, se cierra para poder reemplazar el exe.
Get-Process Relevo, ClaudeBandeja -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400
New-Item -ItemType Directory -Force $dist | Out-Null
# Restos de la version .NET (ya no hacen falta).
Get-ChildItem $dist -File | Where-Object { ($_.Extension -in '.dll', '.pdb', '.json' -and $_.Name -ne 'WebView2Loader.dll') -or $_.Name -like 'ClaudeBandeja*' } | Remove-Item -Force -ErrorAction SilentlyContinue
Copy-Item "$out\relevo.exe" "$dist\Relevo.exe" -Force
# El medidor puede estar ejecutandose (Claude Code lo llama a cada rato): se reintenta.
for ($i = 0; $i -lt 20; $i++) { try { Copy-Item "$out\relevo-medidor.exe" "$dist\Relevo.Medidor.exe" -Force; break } catch { Start-Sleep -Milliseconds 250 } }

# Cargador de WebView2 (Microsoft, redistribuible): lo necesita el panel de la bandeja.
$loader = Get-ChildItem (Split-Path $out) -Recurse -Filter WebView2Loader.dll -ErrorAction SilentlyContinue | Where-Object { $_.DirectoryName -like '*\x64' } | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if ($loader) { Copy-Item $loader.FullName "$dist\WebView2Loader.dll" -Force } else { Write-Warning 'No encontre WebView2Loader.dll' }

# La app Android (si ya se compilo con gradle en .\android) se sirve al celular desde la PC.
$apk = Join-Path $root 'android\app\build\outputs\apk\release\app-release.apk'
if (Test-Path $apk) { Copy-Item $apk (Join-Path $dist 'relevo.apk') -Force; Write-Host 'APK copiada a dist\relevo.apk' }

Write-Host "Listo: $dist\Relevo.exe"
