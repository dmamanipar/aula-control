# Compila y arma las carpetas de prueba para el docente y los alumnos.
# (Sin tildes en el codigo: PowerShell 5.1 las lee mal en archivos sin BOM.)
#
# Uso:  powershell -ExecutionPolicy Bypass -File empaquetado\windows\preparar-prueba.ps1 `
#           -ServidorIp 192.168.1.10 -Equipos PC-01,PC-02
#
# La salida contiene claves privadas: queda FUERA del repositorio.
param(
    [string]$ServidorIp,
    [string[]]$Equipos = @("PC-01", "PC-02"),
    [string]$Salida
)
$ErrorActionPreference = "Stop"
$raiz = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
if (-not $Salida) { $Salida = Join-Path (Split-Path $raiz -Parent) "paquetes" }
# Con -File, "PC-01,PC-02" llega como un solo texto.
$Equipos = $Equipos | ForEach-Object { $_ -split "," } | Where-Object { $_ }

if (-not $ServidorIp) {
    $red = Get-NetIPConfiguration | Where-Object { $_.IPv4DefaultGateway } | Select-Object -First 1
    if (-not $red) { throw "No se detecto la IP. Indiquela con -ServidorIp." }
    $ServidorIp = $red.IPv4Address[0].IPAddress
}

function Test-Exit([string]$paso) {
    if ($LASTEXITCODE -ne 0) { throw "Fallo: $paso" }
}

# Runtime de C enlazado dentro del .exe: los equipos no necesitan Visual C++.
$env:RUSTFLAGS = "-C target-feature=+crt-static"
Push-Location $raiz
try {
    cargo build --release -p aula-cli -p aula-agente
    Test-Exit "compilar herramienta aula y servicio"
    foreach ($app in "consola", "alumno") {
        Push-Location "apps\$app"
        try {
            if (-not (Test-Path node_modules)) { npm ci; Test-Exit "npm ci ($app)" }
            npx tauri build --no-bundle
            Test-Exit "compilar $app"
        } finally { Pop-Location }
    }
} finally { Pop-Location }

$docente = Join-Path $Salida "docente"
New-Item -ItemType Directory -Force $docente | Out-Null
# Dentro quedan las claves del aula, las evidencias y las entregas: solo entran quien
# prepara el aula, el sistema y los administradores. (SID: no dependen del idioma.)
$yo = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
icacls $docente /inheritance:r /grant:r "*${yo}:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" | Out-Null
Test-Exit "proteger la carpeta del docente"
Copy-Item (Join-Path $raiz "apps\consola\src-tauri\target\release\aula-consola.exe") $docente -Force
Copy-Item (Join-Path $raiz "target\release\aula.exe") $docente -Force

$aula = Join-Path $docente "aula.exe"
$pki = Join-Path $docente "pki"
# Los certificados existentes se conservan: regenerarlos dejaria fuera a los equipos ya copiados.
if (-not (Test-Path (Join-Path $pki "ca.key"))) {
    & $aula pki crear $pki
    Test-Exit "crear certificados"
}

foreach ($equipo in $Equipos) {
    $certificado = Join-Path $pki "equipos\$equipo"
    if (-not (Test-Path (Join-Path $certificado "key.pem"))) {
        & $aula pki alta $pki $equipo | Out-Null
        Test-Exit "alta de $equipo"
    }
    $alumno = Join-Path $Salida "alumno-$equipo"
    New-Item -ItemType Directory -Force (Join-Path $alumno "equipo") | Out-Null
    Copy-Item (Join-Path $raiz "apps\alumno\src-tauri\target\release\aula-alumno.exe") $alumno -Force
    Copy-Item (Join-Path $raiz "target\release\aula-agente.exe") $alumno -Force
    Copy-Item (Join-Path $certificado "*.pem") (Join-Path $alumno "equipo") -Force
    "${ServidorIp}:9500" | Set-Content -Encoding ascii (Join-Path $alumno "servidor.txt")
}

Write-Host ""
Write-Host "Paquetes en: $Salida"
Write-Host "Direccion del docente escrita en servidor.txt: ${ServidorIp}:9500"
