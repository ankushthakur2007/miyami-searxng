# Changelog

## 1.0.0

First stable public release of miyami, the self-hosted Rust metasearch engine.

- Versioned Linux amd64 binary and Docker image archives, with SHA-256 checksums.
- SearXNG-compatible search API and configurable providers, localized web interface, and deployment documentation.
- Automated quality gates, advanced CodeQL and Trivy security scanning, dependency updates, vulnerability reporting, and protected release workflow.
- YouTube pagination uses a verified key-free continuation endpoint; removed the embedded upstream client credential.

The release preserves the search and configuration behavior of the release candidate.

## 1.0.0-rc.1

First public release candidate of miyami, a self-hosted metasearch engine written in Rust.

### Highlights

- Concurrent provider searches, deduplicated and ranked results, related searches, instant answers, and knowledge panels.
- SearXNG-compatible query syntax, JSON/CSV/RSS formats, engine preferences, and settings loader.
- Responsive, localized web interface with light/dark themes, image and video results, and infinite scrolling.
- Configurable request timeouts, connection pooling, rate limiting, bot filtering, and optional Valkey-backed rate limits.
- Self-hosted Docker deployment, static Linux binary, health and statistics endpoints, and opt-in Prometheus metrics.
- Locked Rust dependencies, automated CI and release checks, and a non-root container with configurable resource limits.

### Compatibility

The required active public upstream engine set has registry implementations. Engine availability varies by provider, credentials and network. Optional upstream modules, selected configuration options and specialized processor behavior remain areas for improvement. See the README for configuration and API usage.
