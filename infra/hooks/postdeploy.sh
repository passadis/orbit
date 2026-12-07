#!/bin/sh
# After deploy: wait for the server, enroll this machine as the first admin
# with the bootstrap invite, and print what to do next.
set -eu
url="$(azd env get-value ORBIT_URL)"
admin="$(azd env get-value ORBIT_ADMIN_EMAIL)"
invite="$(azd env get-value ORBIT_BOOTSTRAP_INVITE)"
app="$(azd env get-value ORBIT_CONTAINER_APP)"
rg="$(azd env get-value AZURE_RESOURCE_GROUP)"
st="$(azd env get-value AZURE_STORAGE_ACCOUNT)"
share="$(azd env get-value ORBIT_FILE_SHARE)"

printf 'Waiting for %s ' "$url"
i=0
until curl -fsS "$url/health" >/dev/null 2>&1; do
    i=$((i + 1)); [ $i -gt 60 ] && { echo; echo "Server did not become healthy; check: az containerapp logs show -n $app -g $rg --tail 50" >&2; exit 1; }
    printf '.'; sleep 5
done
echo " up."

enrolled=no
if command -v orb >/dev/null 2>&1; then
    if orb whoami "$url" 2>/dev/null | grep -q "$admin"; then
        enrolled=yes
    elif orb login "$url" --invite "$invite" --device "$(hostname) (azd)"; then
        enrolled=yes
    fi
fi

echo
echo "Orbit server: $url  (web admin: $url/login)"
if [ "$enrolled" = yes ]; then
    echo "This machine is enrolled as $admin."
else
    echo "Enroll as $admin (single use, valid 7 days):"
    echo "    orb login $url --invite \$(azd env get-value ORBIT_BOOTSTRAP_INVITE)"
    echo "Install orb first if needed:  curl -fsSL https://raw.githubusercontent.com/passadis/orbit/main/install.sh | sh"
fi
cat <<EOF

Next:
    orb admin create teammate@example.com          # prints their one-time invite
    orb sync $url/$(printf '%s' "$admin" | cut -d@ -f1 | tr 'A-Z' 'a-z')/my-project
    az storage file list --account-name $st --share-name $share --path repos -o table   # repositories on Azure Files
EOF
