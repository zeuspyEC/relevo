# Compila la app de bandeja y el medidor en una sola carpeta: .\dist
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$dist = Join-Path $root 'dist'

# Si la app esta abierta, se cierra para poder reemplazar el exe.
Get-Process ClaudeBandeja -ErrorAction SilentlyContinue | Stop-Process -Force

dotnet publish (Join-Path $root 'src\App\App.csproj') -c Release -o $dist --nologo -v q
if ($LASTEXITCODE -ne 0) { throw 'Fallo la compilacion de la app.' }
dotnet publish (Join-Path $root 'src\Tap\Tap.csproj') -c Release -o $dist --nologo -v q
if ($LASTEXITCODE -ne 0) { throw 'Fallo la compilacion del medidor.' }

Write-Host "Listo: $dist\ClaudeBandeja.exe"
