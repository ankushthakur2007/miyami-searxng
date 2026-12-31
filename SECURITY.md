# Security policy

Please report security vulnerabilities privately using the repository's **Security → Report a vulnerability** feature. Include the affected version, reproducible steps and impact. Avoid publishing exploit details or credentials in public issues.

Use a persistent randomly generated instance secret, keep rate limiting enabled on public instances, restrict trusted proxies and API keys, and apply dependency and container updates. The project uses locked dependency checks in CI and a non-root runtime image.

## Automated scanning

Advanced GitHub CodeQL analysis runs on Rust source, JavaScript and GitHub Actions workflows using the security-and-quality query suite. Trivy scans the repository for dependency vulnerabilities, configuration problems and embedded secrets and uploads results to GitHub code scanning. The CI container build also scans its resulting image, including operating-system and runtime dependencies. Runtime packages are upgraded within the pinned Alpine release branch, and release publication requires a scan without patchable high/critical vulnerabilities or detected high/critical secrets. Scans run on pushes to main, pull requests, a weekly schedule and manual requests. GitHub secret scanning and push protection are enabled.
