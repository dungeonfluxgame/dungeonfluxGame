<#
.SYNOPSIS
    Fast local compile, WASM packaging, focused testing, and disk-prune helper for DungeonFlux.

.DESCRIPTION
    Windows PowerShell 5.1 compatible helper that wraps the fast local iteration profiles
    (`dev-fast`, `playground-wasm-dev`), focused unit/Lua test suites, and safe build-cache
    pruning. Checks free disk space on C: at startup and supports `-LowDisk` to disable
    incremental compilation and use a disposable temp CARGO_TARGET_DIR cleaned on exit.

.PARAMETER Task
    Operation to execute:
      - check-host            : Fast type-check of df-table-host and df-roleplay-script (no link)
      - check-wasm            : Fast WASM type-check of df-playground, df-battlefield, df-account-app
      - build-table           : Build df-table with --profile dev-fast (use -Deploy to copy to artifacts/runtime/df-table.exe)
      - build-playground-wasm : Build df-playground WASM (--profile playground-wasm-dev) + wasm-bindgen into -OutDir
      - test-lua              : Run df-roleplay-script and df-battle-script lua_tests
      - test-fast             : Run focused unit tests across df-roleplay-script, df-campaign-wire, df-playground, and df-table-host
      - prune                 : Safely remove artifacts/build/, target/, and artifacts/tmp/fast-dev/ (never touches development/workflow.sqlite3*)

.PARAMETER Deploy
    When used with `-Task build-table`, copies the built `df-table.exe` to `artifacts/runtime/df-table.exe`.

.PARAMETER LowDisk
    Sets `CARGO_INCREMENTAL=0` and points `CARGO_TARGET_DIR` at a disposable directory under
    `artifacts/tmp/fast-dev/` that is automatically deleted on exit.

.PARAMETER OutDir
    Output directory for `build-playground-wasm` (default: `artifacts/playground/pkg`, matching
    `df-table`'s default `--package` directory).

.PARAMETER Force
    When used with `-Task prune`, allows pruning even if `cargo` or `rustc` processes are running.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet(
        'check-host',
        'check-wasm',
        'build-table',
        'build-playground-wasm',
        'test-lua',
        'test-fast',
        'prune'
    )]
    [string]$Task,

    [switch]$Deploy,
    [switch]$LowDisk,
    [string]$OutDir = "artifacts/playground/pkg",
    [switch]$Force
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
Set-Location $RepoRoot

$ExpectedWasmBindgenVersion = "0.2.129"
$LowDiskWarnGb = 5.0

function Get-DriveCFreeGb {
    $drive = Get-PSDrive -Name C -ErrorAction SilentlyContinue
    if ($null -eq $drive -or $null -eq $drive.Free) {
        return $null
    }
    return [math]::Round(($drive.Free / 1GB), 2)
}

function Invoke-Step {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Label,
        [Parameter(Mandatory = $true)]
        [string]$FilePath,
        [Parameter(Mandatory = $true)]
        [string[]]$Arguments
    )

    Write-Host ""
    Write-Host "==> $Label" -ForegroundColor Cyan
    Write-Host "    $FilePath $($Arguments -join ' ')" -ForegroundColor DarkGray
    & $FilePath @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Step failed ($Label) with exit code $LASTEXITCODE."
    }
}

function Resolve-WasmBindgen {
    $candidates = @()
    if ($env:WASM_BINDGEN) {
        $candidates += $env:WASM_BINDGEN
    }
    $candidates += (Join-Path $RepoRoot "artifacts\cache\wasm-bindgen-$ExpectedWasmBindgenVersion\bin\wasm-bindgen.exe")
    $candidates += (Join-Path $RepoRoot "artifacts\cache\cargo\bin\wasm-bindgen.exe")

    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path $candidate)) {
            return $candidate
        }
    }

    $cmd = Get-Command wasm-bindgen -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }

    throw "wasm-bindgen not found. Install matching version with: cargo install wasm-bindgen-cli --version $ExpectedWasmBindgenVersion"
}

$freeGb = Get-DriveCFreeGb
if ($null -ne $freeGb) {
    Write-Host "Disk C: free space = $freeGb GB" -ForegroundColor Gray
    if ($freeGb -lt $LowDiskWarnGb -and $Task -ne 'prune') {
        Write-Warning "Low disk space on C: ($freeGb GB free < $LowDiskWarnGb GB). Re-run with -LowDisk or run '-Task prune' first."
    }
}

$origTargetDir = $env:CARGO_TARGET_DIR
$origIncremental = $env:CARGO_INCREMENTAL
$tempTargetDir = $null
$exitCode = 0

try {
    if ($LowDisk -and $Task -ne 'prune') {
        $runId = [Guid]::NewGuid().ToString("N").Substring(0, 8)
        $tempTargetDir = Join-Path $RepoRoot "artifacts\tmp\fast-dev\target-$runId"
        New-Item -ItemType Directory -Force -Path $tempTargetDir | Out-Null
        $env:CARGO_TARGET_DIR = $tempTargetDir
        $env:CARGO_INCREMENTAL = "0"
        Write-Host "LowDisk mode active: CARGO_INCREMENTAL=0, CARGO_TARGET_DIR=$tempTargetDir (auto-cleaned on exit)" -ForegroundColor Yellow
    }

    $effectiveTargetDir = if ($env:CARGO_TARGET_DIR) {
        $env:CARGO_TARGET_DIR
    } else {
        Join-Path $RepoRoot "artifacts\build\start-s00"
    }

    switch ($Task) {
        'check-host' {
            Invoke-Step -Label "Type-check df-table-host and df-roleplay-script" `
                -FilePath "cargo" `
                -Arguments @("check", "-p", "df-table-host", "-p", "df-roleplay-script")
        }

        'check-wasm' {
            Invoke-Step -Label "Type-check WASM browser crates" `
                -FilePath "cargo" `
                -Arguments @(
                    "check",
                    "-p", "df-playground",
                    "-p", "df-battlefield",
                    "-p", "df-account-app",
                    "--target", "wasm32-unknown-unknown"
                )
        }

        'build-table' {
            Invoke-Step -Label "Build df-table (--profile dev-fast)" `
                -FilePath "cargo" `
                -Arguments @("build", "--profile", "dev-fast", "-p", "df-table-host", "--bin", "df-table")

            $builtExe = Join-Path $effectiveTargetDir "dev-fast\df-table.exe"
            if (-not (Test-Path $builtExe)) {
                throw "Expected built binary not found at $builtExe"
            }
            Write-Host "Built binary: $builtExe" -ForegroundColor Green

            if ($Deploy) {
                $runtimeDir = Join-Path $RepoRoot "artifacts\runtime"
                New-Item -ItemType Directory -Force -Path $runtimeDir | Out-Null
                $destExe = Join-Path $runtimeDir "df-table.exe"
                $running = Get-Process -Name "df-table" -ErrorAction SilentlyContinue
                if ($running) {
                    Write-Warning "A df-table process is currently running; copying over $destExe may fail if locked."
                }
                Copy-Item -Path $builtExe -Destination $destExe -Force
                Write-Host "Deployed binary to: $destExe" -ForegroundColor Green
            }
        }

        'build-playground-wasm' {
            $wasmBindgen = Resolve-WasmBindgen
            $foundVersion = (& $wasmBindgen --version).Trim()
            if ($foundVersion -ne "wasm-bindgen $ExpectedWasmBindgenVersion") {
                Write-Warning "wasm-bindgen version mismatch: expected 'wasm-bindgen $ExpectedWasmBindgenVersion', found '$foundVersion'."
            }

            Invoke-Step -Label "Build df-playground WASM (--profile playground-wasm-dev)" `
                -FilePath "cargo" `
                -Arguments @(
                    "build",
                    "--profile", "playground-wasm-dev",
                    "-p", "df-playground",
                    "--lib",
                    "--target", "wasm32-unknown-unknown"
                )

            $wasmPath = Join-Path $effectiveTargetDir "wasm32-unknown-unknown\playground-wasm-dev\df_playground.wasm"
            if (-not (Test-Path $wasmPath)) {
                throw "Expected WASM artifact not found at $wasmPath"
            }

            $resolvedOutDir = if ([System.IO.Path]::IsPathRooted($OutDir)) {
                $OutDir
            } else {
                Join-Path $RepoRoot $OutDir
            }
            New-Item -ItemType Directory -Force -Path $resolvedOutDir | Out-Null

            Invoke-Step -Label "Run wasm-bindgen into $resolvedOutDir" `
                -FilePath $wasmBindgen `
                -Arguments @("--target", "web", "--no-typescript", "--out-dir", $resolvedOutDir, $wasmPath)

            Write-Host "Playground WASM package updated in: $resolvedOutDir" -ForegroundColor Green
        }

        'test-lua' {
            Invoke-Step -Label "Test df-roleplay-script" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-roleplay-script")

            Invoke-Step -Label "Test df-battle-script lua_tests" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-battle-script", "lua_tests")
        }

        'test-fast' {
            Invoke-Step -Label "Test df-roleplay-script" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-roleplay-script")

            Invoke-Step -Label "Test df-campaign-wire" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-campaign-wire")

            Invoke-Step -Label "Test df-playground (motion_style_tests)" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-playground", "--lib", "motion_style_tests")

            Invoke-Step -Label "Test df-playground (controls_tests)" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-playground", "--lib", "controls_tests")

            Invoke-Step -Label "Test df-playground (recipient)" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-playground", "--lib", "recipient")

            Invoke-Step -Label "Test df-table-host (mcp_tests)" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-table-host", "--lib", "mcp_tests")

            Invoke-Step -Label "Test df-table-host (lua_runtime_tests)" `
                -FilePath "cargo" `
                -Arguments @("test", "-p", "df-table-host", "--lib", "lua_runtime_tests")
        }

        'prune' {
            $activeBuild = Get-Process -Name "cargo", "rustc" -ErrorAction SilentlyContinue
            if ($activeBuild -and -not $Force) {
                throw "Refusing to prune while cargo/rustc is running. Stop builds or re-run with -Force."
            }

            $beforeGb = Get-DriveCFreeGb
            $pruneTargets = @(
                (Join-Path $RepoRoot "artifacts\build"),
                (Join-Path $RepoRoot "target"),
                (Join-Path $RepoRoot "artifacts\tmp\fast-dev")
            )

            foreach ($dir in $pruneTargets) {
                if (Test-Path $dir) {
                    Write-Host "Removing $dir ..." -ForegroundColor Yellow
                    Remove-Item -Path $dir -Recurse -Force -ErrorAction SilentlyContinue
                }
            }

            $afterGb = Get-DriveCFreeGb
            Write-Host "Prune complete (development/workflow.sqlite3* untouched)." -ForegroundColor Green
            if ($null -ne $beforeGb -and $null -ne $afterGb) {
                $reclaimed = [math]::Round(($afterGb - $beforeGb), 2)
                Write-Host "Disk C: free space: $beforeGb GB -> $afterGb GB (reclaimed ~$reclaimed GB)" -ForegroundColor Green
            }
        }
    }

    Write-Host ""
    Write-Host "fast-dev [$Task] completed successfully." -ForegroundColor Green
} catch {
    Write-Error $_.Exception.Message
    $exitCode = 1
} finally {
    if ($null -ne $tempTargetDir -and (Test-Path $tempTargetDir)) {
        Write-Host "Cleaning disposable LowDisk target dir: $tempTargetDir" -ForegroundColor DarkGray
        Remove-Item -Path $tempTargetDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    if ($null -eq $origTargetDir) {
        Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    } else {
        $env:CARGO_TARGET_DIR = $origTargetDir
    }
    if ($null -eq $origIncremental) {
        Remove-Item Env:CARGO_INCREMENTAL -ErrorAction SilentlyContinue
    } else {
        $env:CARGO_INCREMENTAL = $origIncremental
    }
}

exit $exitCode
