# Before provisioning: pick the first admin and generate their one-time
# bootstrap invite (see preprovision.sh).
$ErrorActionPreference = 'Stop'

$email = azd env get-value ORBIT_ADMIN_EMAIL 2>$null
if ($LASTEXITCODE -ne 0 -or -not $email) {
    $email = az account show --query user.name -o tsv 2>$null
    if (-not ($email -match '^[^@\s]+@[^@\s]+\.[^@\s]+$')) {
        Write-Error "Set the first admin's email:  azd env set ORBIT_ADMIN_EMAIL you@example.com"
        exit 1
    }
    azd env set ORBIT_ADMIN_EMAIL $email.ToLowerInvariant() | Out-Null
}

$invite = azd env get-value ORBIT_BOOTSTRAP_INVITE 2>$null
if ($LASTEXITCODE -ne 0 -or -not $invite) {
    $alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789'
    $bytes = [System.Security.Cryptography.RandomNumberGenerator]::GetBytes(20)
    $code = -join ($bytes | ForEach-Object { $alphabet[$_ % 32] })
    $code = '{0}-{1}-{2}-{3}' -f $code.Substring(0, 5), $code.Substring(5, 5), $code.Substring(10, 5), $code.Substring(15, 5)
    azd env set ORBIT_BOOTSTRAP_INVITE $code | Out-Null
    Write-Host "Generated the bootstrap invite for $(azd env get-value ORBIT_ADMIN_EMAIL)."
}
exit 0
