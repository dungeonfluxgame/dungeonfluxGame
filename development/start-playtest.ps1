<#
.SYNOPSIS
    Starts a complete 1-6 player DungeonFlux playtest stack (df-battle + df-table) with
    same-origin /battle reverse proxy, LAN player listener, and 6 seeded shared starter heroes.

.PARAMETER TablePort
    Loopback developer/TV port for df-table (default: 7979).

.PARAMETER PlayersPort
    LAN player listener port for phones (default: 7980).

.PARAMETER BattlePort
    Internal loopback port for df-battle (default: 7892; proxied on TablePort & PlayersPort).

.PARAMETER PublicOrigin
    Optional HTTPS public origin (e.g. https://table.example.com from Cloudflare Tunnel / Tailscale
    Serve / ngrok). Required by iOS Safari & Android Chrome to enable phone microphone (STT).

.PARAMETER SeedStarters
    Seeds 6 ready-to-play shared starter heroes after startup (default: $true).
#>
param(
    [int]$TablePort = 7979,
    [int]$PlayersPort = 7980,
    [int]$BattlePort = 7892,
    [string]$PublicOrigin = "",
    [bool]$SeedStarters = $true
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "artifacts/build/start-s00" }
$BattleBin = Join-Path $TargetDir "debug\df-battle.exe"
$TableBin = Join-Path $TargetDir "debug\df-table.exe"

if (-not (Test-Path $BattleBin) -or -not (Test-Path $TableBin)) {
    Write-Host "Building df-battle and df-table into $TargetDir..." -ForegroundColor Cyan
    $env:CARGO_TARGET_DIR = $TargetDir
    cargo build -p df-battle-host --bin df-battle -p df-table-host --bin df-table --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$LogDir = Join-Path $RepoRoot "artifacts\tmp\playtest-session"
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null

# Stop any stale local df-table / df-battle processes before launching fresh ones.
$Existing = Get-Process df-table, df-battle -ErrorAction SilentlyContinue
if ($Existing) {
    Write-Host "Stopping existing df-table/df-battle processes before restart..." -ForegroundColor Yellow
    $Existing | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
}

# Load .env if present (for AI/TTS/STT keys) without overriding already-set environment variables.
$DotEnv = Join-Path $RepoRoot ".env"
if (Test-Path $DotEnv) {
    Get-Content $DotEnv | ForEach-Object {
        if ($_ -match '^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)\s*$') {
            $k = $Matches[1]
            $v = $Matches[2].Trim('"').Trim("'")
            if (-not (Get-Item "Env:$k" -ErrorAction SilentlyContinue)) {
                Set-Item "Env:$k" $v
            }
        }
    }
}

$BattleUrl = "http://127.0.0.1:$BattlePort"
$env:DF_BATTLE_URL = $BattleUrl
if (-not $env:DF_BATTLE_LEVELS_DIR) {
    $DefaultLevels = Join-Path $env:USERPROFILE "Desktop\CounterSplat\assets\levels"
    $env:DF_BATTLE_LEVELS_DIR = if (Test-Path $DefaultLevels) { $DefaultLevels } else { "assets/battle/levels" }
}
if (-not $env:DF_BATTLE_ASSETS_DIR) { $env:DF_BATTLE_ASSETS_DIR = Join-Path $RepoRoot "assets\battle" }
if (-not $env:DF_SRD_MANIFEST) { $env:DF_SRD_MANIFEST = Join-Path $RepoRoot "content\srd-5.2.1\manifest.json" }

Write-Host "Starting df-battle on 127.0.0.1:$BattlePort (proxied via df-table)..." -ForegroundColor Cyan
$BattleProc = Start-Process -FilePath $BattleBin -ArgumentList @(
    "serve", "--port", "$BattlePort",
    "--levels", $env:DF_BATTLE_LEVELS_DIR,
    "--assets", $env:DF_BATTLE_ASSETS_DIR
) -RedirectStandardOutput (Join-Path $LogDir "battle.out.log") `
  -RedirectStandardError (Join-Path $LogDir "battle.err.log") -PassThru -NoNewWindow

$TableArgs = @(
    "serve", "--port", "$TablePort",
    "--players", "$PlayersPort",
    "--scenario", "development/market-thread.sh"
)
if ($PublicOrigin -ne "") {
    $TableArgs += @("--public-origin", $PublicOrigin)
}

Write-Host "Starting df-table on TV :$TablePort and Players :$PlayersPort..." -ForegroundColor Cyan
$TableProc = Start-Process -FilePath $TableBin -ArgumentList $TableArgs `
  -RedirectStandardOutput (Join-Path $LogDir "table.out.log") `
  -RedirectStandardError (Join-Path $LogDir "table.err.log") -PassThru -NoNewWindow

# Wait for both servers to become healthy (fail fast if either exits).
$Ready = $false
for ($i = 0; $i -lt 40; $i++) {
    Start-Sleep -Milliseconds 500
    if ($BattleProc.HasExited) {
        Write-Error "df-battle exited early (code $($BattleProc.ExitCode)). Check $LogDir\battle.err.log"
        Stop-Process -Id $TableProc.Id -Force -ErrorAction SilentlyContinue
        exit 1
    }
    if ($TableProc.HasExited) {
        Write-Error "df-table exited early (code $($TableProc.ExitCode)). Check $LogDir\table.err.log"
        Stop-Process -Id $BattleProc.Id -Force -ErrorAction SilentlyContinue
        exit 1
    }
    try {
        $null = Invoke-RestMethod -Uri "http://127.0.0.1:$BattlePort/battle/levels.json" -TimeoutSec 2
        $null = Invoke-RestMethod -Uri "http://127.0.0.1:$TablePort/dev/host/status" -TimeoutSec 2
        $Ready = $true
        break
    } catch {}
}

if (-not $Ready) {
    Write-Error "Servers did not become ready within 20s. Check logs in $LogDir."
    Stop-Process -Id $BattleProc.Id,$TableProc.Id -Force -ErrorAction SilentlyContinue
    exit 1
}

if ($SeedStarters) {
    try {
        $Seeded = Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:$TablePort/dev/players/seed-starters" `
            -ContentType "application/json" -Body "{}" -TimeoutSec 5
        Write-Host "Seeded 6 shared starter heroes for instant 1-6 player onboarding." -ForegroundColor Green
    } catch {
        Write-Warning "Could not seed starters: $_"
    }
}

$PlayersInfo = Invoke-RestMethod -Uri "http://127.0.0.1:$TablePort/dev/players" -TimeoutSec 3
$LanIp = (Get-NetIPAddress -AddressFamily IPv4 | Where-Object {
    $_.IPAddress -notlike "127.*" -and $_.IPAddress -notlike "169.254.*" -and $_.PrefixOrigin -ne "WellKnown"
} | Select-Object -First 1 -ExpandProperty IPAddress)
$PhoneBase = if ($PublicOrigin -ne "") { $PublicOrigin.TrimEnd('/') } elseif ($LanIp) { "http://${LanIp}:$PlayersPort" } else { "http://127.0.0.1:$PlayersPort" }

Write-Host ""
Write-Host "=== DungeonFlux 6-Player Playtest Ready ===" -ForegroundColor Green
Write-Host "  TV Screen     : http://127.0.0.1:$TablePort/playground"
Write-Host "  Phone Join    : $PhoneBase/play"
Write-Host "  Phone QR Page : http://127.0.0.1:$TablePort/playground/phone-link"
Write-Host "  Room Code     : $($PlayersInfo.value.room_code)"
Write-Host "  Host Claim    : $($PlayersInfo.value.host_link)"
Write-Host "  3D Battle     : Proxied same-origin at $PhoneBase/battle & $PhoneBase/hand"
if ($PublicOrigin -eq "") {
    Write-Host "  Voice / STT   : Typing works over LAN HTTP. For iOS/Android microphone STT, expose :$PlayersPort via HTTPS (e.g. cloudflared tunnel --url http://127.0.0.1:$PlayersPort) and pass -PublicOrigin https://..." -ForegroundColor Yellow
}
Write-Host "  PIDs          : df-table=$($TableProc.Id), df-battle=$($BattleProc.Id)"
Write-Host "  Logs          : $LogDir"
Write-Host "===========================================" -ForegroundColor Green
