# Orbit installer for Windows: installs orb.exe and orb-server.exe.
#
#   irm https://get.orbitvcs.com/install.ps1 | iex
#
# Environment overrides: ORBIT_VERSION (default latest), ORBIT_INSTALL_DIR
# (default %LOCALAPPDATA%\Programs\orbit), ORBIT_REPO, ORBIT_NO_PROMPT=1.
# Verifies the archive against SHA256SUMS; no admin rights needed.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repo    = if ($env:ORBIT_REPO) { $env:ORBIT_REPO } else { 'passadis/orbit' }
$version = if ($env:ORBIT_VERSION) { $env:ORBIT_VERSION } else { 'latest' }
$dir     = if ($env:ORBIT_INSTALL_DIR) { $env:ORBIT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\orbit' }

$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    'AMD64' { 'x86_64' }
    'ARM64' { 'aarch64' }
    default { throw "Unsupported architecture: $($env:PROCESSOR_ARCHITECTURE)" }
}
$asset = "orbit-$arch-pc-windows-msvc.zip"
$base = if ($version -eq 'latest') { "https://github.com/$repo/releases/latest/download" }
        else { "https://github.com/$repo/releases/download/$version" }

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("orbit-" + [Guid]::NewGuid())
New-Item -ItemType Directory $tmp | Out-Null
try {
    Write-Host "Orbit installer: $arch-pc-windows-msvc ($version)"
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest "$base/$asset" -OutFile (Join-Path $tmp $asset) -UseBasicParsing
    Invoke-WebRequest "$base/SHA256SUMS" -OutFile (Join-Path $tmp 'SHA256SUMS') -UseBasicParsing

    $line = Get-Content (Join-Path $tmp 'SHA256SUMS') | Where-Object { $_ -match "\s$([regex]::Escape($asset))$" } | Select-Object -First 1
    if (-not $line) { throw "$asset is not listed in SHA256SUMS" }
    $expected = ($line -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash (Join-Path $tmp $asset) -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($expected -ne $actual) { throw "Checksum mismatch for $asset (expected $expected, got $actual)" }
    Write-Host '  checksum verified'

    Expand-Archive (Join-Path $tmp $asset) -DestinationPath $tmp -Force
    New-Item -ItemType Directory -Force $dir | Out-Null
    foreach ($bin in 'orb.exe', 'orb-server.exe') {
        $src = Join-Path $tmp $bin
        if (Test-Path $src) {
            Copy-Item $src (Join-Path $dir $bin) -Force
            Write-Host "  installed $(Join-Path $dir $bin)"
        }
    }
    if (-not (Test-Path (Join-Path $dir 'orb.exe'))) { throw 'Archive did not contain orb.exe' }
    # Web admin UI for `orb server start`, next to the binaries.
    if (Test-Path (Join-Path $tmp 'web\index.html')) {
        $web = Join-Path $dir 'web'
        Remove-Item -Recurse -Force $web -ErrorAction SilentlyContinue
        Copy-Item -Recurse (Join-Path $tmp 'web') $web
        Write-Host "  installed web UI to $web"
    }
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (-not (($userPath -split ';') -contains $dir)) {
    [Environment]::SetEnvironmentVariable('Path', (($userPath.TrimEnd(';') + ";$dir").TrimStart(';')), 'User')
    Write-Host "  added $dir to your user PATH (open a new terminal)"
}
$env:Path = "$dir;$env:Path"
& (Join-Path $dir 'orb.exe') --version

if ($env:ORBIT_NO_PROMPT -ne '1' -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
    $answer = Read-Host 'Connect an AI model to Orbit now (Claude, OpenAI, Ollama, ...)? [y/N]'
    if ($answer -match '^(y|yes)$') { & (Join-Path $dir 'orb.exe') ai setup }
    else { Write-Host "Skipped. Run 'orb ai setup' any time." }
}

Write-Host ''
Write-Host 'Next steps:'
Write-Host '  orb init; orb save -m "first snapshot"      # local versioning'
Write-Host '  orb server start                            # private server; you become its admin'
Write-Host '  orb admin create teammate@example.com       # one-time invite (no tokens, no passwords)'
Write-Host '  orb login https://<server> --invite <CODE>  # enroll this device with a team server'
Write-Host '  orb ai "what changed this week?"            # ask your connected model'
Write-Host '  claude mcp add orbit -- orb mcp             # or any MCP client: repo tools for AI agents'
