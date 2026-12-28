# Builds the port's cooker (Windows): one program with its window, its tools and NVForever's descriptions of the
# game's files in it, dist\Fallout New Vegas Cooker.exe. Nothing of the game is in it.
# Usage: powershell -File package-cooker.ps1 [-Out <folder>]
param([string]$Out = "dist")

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

# The C runtime linked in (+crt-static): the tools run on a PC without the Visual C++
# Redistributable (2026-12-03: on another PC the cooker "did not open", VCRUNTIME140.dll
# missing). Given with --target, the flag reaches the tools only, not the build scripts and
# proc-macros, which are built for the host apart (target\release stays as it was).
$triple = "x86_64-pc-windows-msvc"
# The builder's folders (and with them the Windows user's name) stay out of the programs: rustc writes
# the source files' paths into them, for its error messages (2026-12-26: hundreds in every tool).
$version = (Select-String -Path crates\nvv-cooker\Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { "$env:USERPROFILE\.rustup" }
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$flags = @("-Ctarget-feature=+crt-static", "-Clink-arg=/PDBALTPATH:%_PDB%")
# (The last that fits is taken.)
foreach ($p in @(@($env:USERPROFILE, "home"), @($rustupHome, "rustup"), @($cargoHome, "cargo"), @((Split-Path -Parent $root), "src"), @($targetDir, "target"))) {
    foreach ($w in @($p[0].Replace("/", "\"), $p[0].Replace("\", "/")) | Select-Object -Unique) { $flags += "--remap-path-prefix=$w=$($p[1])" }
}
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
# C and C++ sources write theirs in assert(), which a release has no use for.
$env:CFLAGS_x86_64_pc_windows_msvc = "/DNDEBUG"
$env:CXXFLAGS_x86_64_pc_windows_msvc = "/DNDEBUG"
& cargo build --profile cooker --target $triple -p nvv-cooker-ui --bin nvv-cooker-ui
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
Remove-Item Env:\CFLAGS_x86_64_pc_windows_msvc, Env:\CXXFLAGS_x86_64_pc_windows_msvc, Env:\CARGO_ENCODED_RUSTFLAGS

New-Item -ItemType Directory -Force $Out | Out-Null
# Built where CARGO_TARGET_DIR says (another drive when this one is full), else .\target.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
# What no program may hold: the Visual C++ runtime's name (it would need it installed), the builder's name and folders.
$never = @("VCRUNTIME140", "\Users\$env:USERNAME", "/Users/$env:USERNAME", $root, $root.Replace("\", "/"), $targetDir.Replace("/", "\"), $targetDir.Replace("\", "/"))
function Add-Program([string]$From, [string]$To) {
    $bytes = [System.IO.File]::ReadAllBytes((Resolve-Path $From))
    # As bytes, and as Windows' own wide letters, at even and odd places.
    $texts = @([System.Text.Encoding]::GetEncoding(28591).GetString($bytes), [System.Text.Encoding]::Unicode.GetString($bytes), [System.Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1))
    foreach ($n in $never) { foreach ($t in $texts) { if ($t.IndexOf($n, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "$From holds '$n'" } } }
    Copy-Item $From $To
}
$exe = "$Out\Fallout New Vegas Cooker.exe"
Add-Program "$target\$triple\cooker\nvv-cooker-ui.exe" $exe
Write-Host ("{0} {1} ({2:N1} MiB)  SHA-256 {3}" -f (Resolve-Path $exe), $version, ((Get-Item $exe).Length / 1MB), (Get-FileHash $exe -Algorithm SHA256).Hash)
