# miyami

[![CI](https://github.com/ankushthakur2007/miyami-searxng/actions/workflows/ci.yml/badge.svg)](https://github.com/ankushthakur2007/miyami-searxng/actions/workflows/ci.yml) [![Release](https://img.shields.io/github/v/release/ankushthakur2007/miyami-searxng)](https://github.com/ankushthakur2007/miyami-searxng/releases) [![License](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](LICENSE) [![Code Security](https://github.com/ankushthakur2007/miyami-searxng/actions/workflows/security.yml/badge.svg)](https://github.com/ankushthakur2007/miyami-searxng/actions/workflows/security.yml)

**A self-hosted metasearch engine written in Rust, with a SearXNG-compatible API and a responsive web interface.**

miyami queries search providers concurrently, merges duplicate results and ranks them using weighted reciprocal-rank fusion, provider agreement and relevance signals. It runs as a single Rust server with an embedded web interface.

## Features

- Concurrent general, image, video, news, map, music, book, IT, science, file and shopping search.
- SearXNG-shaped settings, engine bangs, preferences and JSON, CSV and RSS search formats.
- Related searches, instant answers, knowledge panels, previews, personalized engine selection and localized light/dark interface.
- Configurable timeouts, engine suspension and retry handling, connection pooling, bot filtering and rate limits.
- Non-root Docker container, health endpoints, engine statistics and optional Prometheus metrics.

## Performance

Same-host snapshot against the Python SearXNG service, measured January 2, 2027.

| Metric | miyami | Python SearXNG |
| --- | ---: | ---: |
| Median search latency | **0.99 s** | 1.35 s |
| 10 concurrent searches | **1.53 s** | 6.73 s |
| Container memory after run | **16.9 MiB** | 264.6 MiB |
| Docker image size | **55.9 MB** | 1.40 GB |

See the [benchmark details](docs/BENCHMARKS.md) for the test setup and comparison limits. Search-provider availability affects live timings and result counts.

## Quick start

Install Docker with Compose and OpenSSL. Clone the repository and create a persistent instance secret.

```bash
git clone https://github.com/ankushthakur2007/miyami-searxng.git
cd miyami-searxng
umask 077
printf 'SEARXNG_SECRET=%s\n' "$(openssl rand -hex 32)" > .env
docker compose up -d --build
```

The `-d` flag runs miyami in the background. Compose uses `restart: unless-stopped`, so the server starts again after Docker restarts unless you explicitly stop it with `docker compose stop`.

Open **http://127.0.0.1:8081**. The default Compose configuration publishes the server on loopback. To expose it behind a reverse proxy, configure the binding, trusted proxies and public URL as described in [deployment](docs/DEPLOYMENT.md).

```bash
curl -fsS http://127.0.0.1:8081/healthz
docker compose logs -f searxng-rs
```

Keep `.env` and your settings across upgrades. [Releases](https://github.com/ankushthakur2007/miyami-searxng/releases) provide versioned Linux amd64 binaries and Docker image archives when the release workflow completes. For an image archive, verify its SHA-256 checksum and import it with `docker load -i <archive.tar>`, then start it using `MIYAMI_IMAGE=miyami:<version> docker compose up -d --no-build`.

## Configuration

Edit [`deploy/settings.yml`](deploy/settings.yml). It merges the built-in SearXNG-shaped settings with a curated engine list. Set the engine list, search languages, timeouts, proxies, weights and output formats to suit your instance. Restart the service after changes.

- `general.instance_name` sets the instance name.
- `server.base_url` or `SEARXNG_BASE_URL` sets the public URL.
- `server.limiter`, `server.rate_limit`, `server.trusted_proxies`, `server.pass_ip` and `server.api_keys` configure access controls.
- `search` and `ui` configure default search behavior and the interface.
- `outgoing` and `engines` configure requests to external providers.

Provider availability varies by IP, credentials, and upstream service behavior. Check `/stats`, `/stats/errors`, and `/config` on your instance.

## Searching

| Syntax | Meaning |
| --- | --- |
| `!ddg`, `!wp`, `!images` | Select an engine or category |
| `:en`, `:de-DE` | Set the search language |
| `<3` | Set the timeout in seconds |
| `!!` | Redirect to the first result |
| `!!gh` | External bang shortcut |
| `site:example.com` | Restrict the host |
| `filetype:pdf` | Restrict the file type |
| `intitle:word`, `inurl:word` | Match a title or URL |
| `before:2024-01-01`, `after:2024-01-01` | Restrict result dates |
| `-word`, `"exact phrase"` | Exclude a word or match a phrase |

The search syntax reference is also accessible in the web interface.

## HTTP API

```bash
curl -fsSG http://127.0.0.1:8081/search-api --data-urlencode 'query=rust programming'
```

| Endpoint | Purpose |
| --- | --- |
| `/search` | GET/POST search; `format=html`, `json`, `csv` or `rss` |
| `/search-api` | JSON search with `query` or `q` |
| `/autocompleter` | Autocomplete suggestions |
| `/config`, `/api` | Engine configuration and API discovery |
| `/preferences` | Cookie-based preferences |
| `/stats`, `/stats/errors` | Engine stats and errors |
| `/healthz` | Health and version |
| `/metrics` | Prometheus metrics when enabled by the operator |

The JSON response contains `query`, `number_of_results`, `results`, `answers`, `corrections`, `infoboxes`, `suggestions` and `unresponsive_engines`. Programmatic clients should use `/search-api` and configure access controls as appropriate. The regular `/search` route applies the instance's browser request filtering.

## Architecture

| Crate | Responsibility |
| --- | --- |
| `sxn-core` | Models, configuration, query parsing, HTTP client and preferences |
| `sxn-engines` | Provider implementations, registry and generic JSON/XPath support |
| `sxn-web` | Axum routes, search orchestration, ranking, templates, localization and limiter |
| `sxn-server` | Process entry point and server configuration |

See [deployment](docs/DEPLOYMENT.md) for public access, resource limits, backups, upgrades and operation. For development and contribution guidelines see [CONTRIBUTING.md](CONTRIBUTING.md).

## Compatibility and status

miyami implements the active public upstream engine set and many SearXNG routes, plugins, formats and preferences. Optional engines, configuration fields and provider-specific behavior continue to evolve. External search providers set their own access policies and may become unavailable. See the engine source and [fixture coverage](crates/sxn-engines/tests/COVERAGE.md) for implementation details.

## License

[AGPL-3.0-or-later](LICENSE). This project is an independent Rust implementation using settings, data and translations derived from the [SearXNG project](https://github.com/searxng/searxng).
