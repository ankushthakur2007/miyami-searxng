# Security policy

Please report security vulnerabilities privately using the repository's **Security → Report a vulnerability** feature. Include the affected version, reproducible steps and impact. Avoid publishing exploit details or credentials in public issues.

Use a persistent randomly generated instance secret, keep rate limiting enabled on public instances, restrict trusted proxies and API keys, and apply dependency and container updates. The project uses locked dependency checks in CI and a non-root runtime image.
