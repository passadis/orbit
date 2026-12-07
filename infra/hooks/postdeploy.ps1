# After deploy: wait for the server, enroll this machine as the first admin
# with the bootstrap invite, and print what to do next (see postdeploy.sh).
$ErrorActionPreference = 'Stop'
$url    = azd env get-value ORBIT_URL
$admin  = azd env get-value ORBIT_ADMIN_EMAIL
$invite = azd env get-value ORBIT_BOOTSTRAP_INVITE
$app    = azd env get-value ORBIT_CONTAINER_APP
$rg     = azd env get-value AZURE_RESOURCE_GROUP
$st     = azd env get-value AZURE_STORAGE_ACCOUNT
$share  = azd env get-value ORBIT_FILE_SHARE

Write-Host -NoNewline "Waiting for $url "
$ok = $false
for ($i = 0; $i -lt 60; $i++) {
    try { Invoke-WebRequest -UseBasicParsing "$url/health" -TimeoutSec 10 | Out-Null; $ok = $true; break } catch { Write-Host -NoNewline '.'; Start-Sleep 5 }
}
if (-not $ok) { Write-Error "Server did not become healthy; check: az containerapp logs show -n $app -g $rg --tail 50"; exit 1 }
Write-Host ' up.'

$enrolled = $false
if (Get-Command orb -ErrorAction SilentlyContinue) {
    $who = orb whoami $url 2>$null
    if ($who -match [regex]::Escape($admin)) { $enrolled = $true }
    else {
        orb login $url --invite $invite --device "$env:COMPUTERNAME (azd)"
        $enrolled = ($LASTEXITCODE -eq 0)
    }
}

Write-Host ""
Write-Host "Orbit server: $url  (web admin: $url/login)"
if ($enrolled) { Write-Host "This machine is enrolled as $admin." }
else {
    Write-Host "Enroll as $admin (single use, valid 7 days):"
    Write-Host "    orb login $url --invite (azd env get-value ORBIT_BOOTSTRAP_INVITE)"
    Write-Host "Install orb first if needed:  irm https://raw.githubusercontent.com/passadis/orbit/main/install.ps1 | iex"
}
$ns = ($admin -split '@')[0].ToLowerInvariant()
Write-Host @"

Next:
    orb admin create teammate@example.com          # prints their one-time invite
    orb sync $url/$ns/my-project
    az storage file list --account-name $st --share-name $share --path repos -o table   # repositories on Azure Files
"@
exit 0
