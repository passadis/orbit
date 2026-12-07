#!/bin/sh
# Before provisioning: pick the first admin and generate their one-time
# bootstrap invite. Both live in the azd environment (.azure/<env>/.env, not
# committed); the invite also goes to Key Vault, where the container reads it.
# The invite is single use and expires 7 days after the server first starts.
set -eu

if [ -z "$(azd env get-value ORBIT_ADMIN_EMAIL 2>/dev/null || true)" ]; then
    email="$(az account show --query user.name -o tsv 2>/dev/null || true)"
    case "$email" in
        *@*.*) ;;
        *) echo "Set the first admin's email:  azd env set ORBIT_ADMIN_EMAIL you@example.com" >&2; exit 1 ;;
    esac
    azd env set ORBIT_ADMIN_EMAIL "$(printf '%s' "$email" | tr 'A-Z' 'a-z')" >/dev/null
fi

if [ -z "$(azd env get-value ORBIT_BOOTSTRAP_INVITE 2>/dev/null || true)" ]; then
    # 20 characters from a 32-symbol alphabet: 100 bits.
    code="$(LC_ALL=C tr -dc 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789' </dev/urandom | head -c 20)"
    code="$(printf '%s' "$code" | sed 's/\(.....\)\(.....\)\(.....\)\(.....\)/\1-\2-\3-\4/')"
    azd env set ORBIT_BOOTSTRAP_INVITE "$code" >/dev/null
    echo "Generated the bootstrap invite for $(azd env get-value ORBIT_ADMIN_EMAIL)."
fi
