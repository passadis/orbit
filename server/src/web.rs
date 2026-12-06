//! Serves the built web admin UI from the same origin as the API, so there
//! is no CORS, no proxy, and no token in browser storage. The CSP allows
//! only this origin plus the hashes of the inline bootstrap scripts that the
//! SvelteKit build puts in index.html.

use axum::http::{HeaderName, HeaderValue};
use axum::Router;
use base64::Engine;
use sha2::{Digest, Sha256};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

fn inline_script_hashes(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<script") {
        let after = &rest[start..];
        let Some(tag_end) = after.find('>') else { break };
        let tag = &after[..tag_end];
        let body_start = tag_end + 1;
        let Some(close) = after[body_start..].find("</script>") else { break };
        let body = &after[body_start..body_start + close];
        if !tag.contains("src=") && !body.trim().is_empty() {
            out.push(format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(Sha256::digest(body.as_bytes()))));
        }
        rest = &after[body_start + close..];
    }
    out
}

pub fn csp_for(index_html: &str) -> String {
    format!(
        "default-src 'self'; script-src 'self' {}; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; \
         font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
        inline_script_hashes(index_html).join(" ")
    )
}

pub fn router(root: &str) -> Option<Router> {
    let index = std::path::Path::new(root).join("index.html");
    let html = std::fs::read_to_string(&index).ok()?;
    let csp = csp_for(&html);
    let serve = ServeDir::new(root).fallback(ServeFile::new(index));
    Some(
        Router::new()
            .fallback_service(serve)
            .layer(SetResponseHeaderLayer::overriding(HeaderName::from_static("content-security-policy"), HeaderValue::from_str(&csp).ok()?))
            .layer(SetResponseHeaderLayer::overriding(HeaderName::from_static("x-frame-options"), HeaderValue::from_static("DENY")))
            .layer(SetResponseHeaderLayer::overriding(HeaderName::from_static("referrer-policy"), HeaderValue::from_static("no-referrer"))),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn hashes_only_inline_scripts() {
        let h = super::inline_script_hashes(r#"<script src="/a.js"></script><script>boot()</script><script type="module">x()</script>"#);
        assert_eq!(h.len(), 2);
        assert!(super::csp_for("<script>boot()</script>").contains("'sha256-"));
    }
}
