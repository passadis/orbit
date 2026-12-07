# Orbit web admin UI

SvelteKit + Tailwind, built as static files (`adapter-static`) and served by
`orb-server` from `ORB_WEB_ROOT` on the same origin as the API. There's no
separate web server and no proxy.

- **`/login`**: enroll this browser with a one-time invite. WebCrypto creates
  a **non-extractable** Ed25519 key and stores it in IndexedDB. A link of the
  form `https://server/login#invite=CODE` pre-fills the code (the fragment is
  never sent to the server).
- **`/dashboard`**: your access and repositories, with copyable clone commands.
- **`/admin`**: users, device keys (revoke), invites, permissions, repository
  grants, all repositories, and CI trust rules.

Every API call is signed exactly like the CLI's (RFC 9421, see
`src/lib/api/client.ts`). Signing out revokes this browser's key on the server.
The server sends a CSP that allows only this origin plus the hashes of the
inline scripts in `index.html`.

```bash
npm ci
npm run check
npm run build                                       # -> build/
ORB_WEB_ROOT=$PWD/build orb server start            # or any orb-server
```

Ed25519 in WebCrypto needs Chrome/Edge 137+, Firefox 129+, or Safari 17+.
