# Security Policy

If you find a security vulnerability in fondasi-rust, please do **not** open a
public issue. Instead, open a
[private security advisory](https://github.com/maulanashalihin/fondasi-rust/security/advisories/new)
so it can be fixed before disclosure.

Scope notes:

- The session cookie is `HttpOnly` + `SameSite=Lax` (and `Secure` when
  `APP_ENV=prod` behind HTTPS). Always deploy prod behind TLS.
- Auth endpoints are rate-limited in-memory (20 req/min/IP). For
  multi-instance deployments, put a shared rate limiter / WAF in front.
- `EMAIL_DRIVER=log` prints reset links to stdout — never use it in prod.
