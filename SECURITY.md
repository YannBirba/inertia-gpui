# Security policy

## Reporting a vulnerability

Please report vulnerabilities privately through
[GitHub's security advisories](https://github.com/YannBirba/inertia-gpui/security/advisories/new),
not in a public issue. Include the version, what an attacker controls (server responses, URLs, the
WebSocket server, local files) and, if possible, a failing test.

## Supported versions

Only the latest release gets fixes before 1.0.

## Audit

The last review is in [docs/SECURITY-AUDIT.md](docs/SECURITY-AUDIT.md). `cargo audit` runs in CI on
every push.
