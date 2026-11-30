# Security policy

## Reporting a vulnerability

Please **do not open a public issue** for security problems. Use GitHub's private reporting:
**Security → Report a vulnerability** on this repository. You will get an answer within a few days.

## Scope and data handling

`slowlog` reads slow query logs, which usually contain real queries and therefore real data. By design it:

- never connects to a database or to the network (no telemetry);
- never prints log contents in debug output;
- writes JSON exports with `0600` permissions on Unix and warns that the sample SQL contains real literals.

Please **never attach real slow logs or exports** to issues or pull requests; synthetic data can be generated with
`cargo run -p slowlog-core --example gen_log`.

## Automated checks

CI runs `cargo clippy -D warnings`, CodeQL, Semgrep (Rust, security-audit, secrets, GitHub Actions rules),
`cargo audit` (RustSec), dependency review on pull requests and gitleaks over the full history. Dependabot keeps
Cargo and GitHub Actions dependencies up to date.
