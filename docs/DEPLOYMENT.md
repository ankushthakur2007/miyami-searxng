# Deployment

## Configuration and local access

The Compose service listens on port 8080 in its container and publishes `127.0.0.1:8081` on the host. Set `MIYAMI_PORT` or `MIYAMI_BIND_ADDRESS` in `.env` to change the host port or address. Use a persistent randomly generated `SEARXNG_SECRET`; a secret is required to start the Compose service. Edit `deploy/settings.yml` to configure search providers, categories, requests and plugins.

For hostname rules stored in an external YAML file, mount the file into the container at the corresponding path relative to `/etc/searxng/settings.yml`. Recreate the container after changing environment or volume settings.

## Public deployment

A public instance should be served behind a reverse proxy with TLS. Set `SEARXNG_BASE_URL` to the public HTTPS URL and configure `server.trusted_proxies` to the precise proxy addresses or networks. Keep rate limiting and bot filtering enabled. Set `server.public_instance: true` for public-instance behavior; configure allowed API keys and quotas for automated use. Limit `server.pass_ip` to explicitly trusted clients. Avoid broad allowlists when placing the server behind a shared proxy. Keep the management port on loopback or a private network.

For Prometheus access, configure `general.open_metrics` with a nonempty password and protect the endpoint with HTTP Basic authentication. The example deployment disables external metrics. Internal engine statistics remain available.

## Resource limits and operations

The Compose service runs detached with `docker compose up -d` and uses the `unless-stopped` restart policy. It resumes after Docker restarts unless an operator has explicitly stopped it.

The example Compose deployment has a 256 MiB memory limit, 2 CPU allocation, read-only filesystem, dropped capabilities and bounded container log storage. Adjust `MIYAMI_MEMORY_LIMIT` and `MIYAMI_CPUS` for expected concurrency and provider fan-out. Tune request timeouts, connection pool sizes and quotas according to application traffic and provider limits. Valkey configuration can provide shared rate-limit state for instances that need it. For several replicas, use a reverse proxy or load balancer and service discovery, with shared secrets and suitable shared limiter configuration. Avoid publishing the same fixed host port from multiple containers.

```bash
docker compose ps
docker compose logs --tail=100 searxng-rs
curl -fsS http://127.0.0.1:8081/healthz
```

## Versioned releases and upgrades

Download the Linux amd64 static binary or Docker archive and `SHA256SUMS` from the [releases page](https://github.com/ankushthakur2007/miyami-searxng/releases). Check the downloaded files against their SHA-256 digests before use.

```bash
docker load -i miyami-1.0.0-linux-amd64.tar
MIYAMI_IMAGE=miyami:1.0.0 docker compose up -d --no-build --wait
```

Keep the previous image tag and the existing `.env` and configuration when upgrading. Roll back by setting `MIYAMI_IMAGE` to that previous tag and recreating the service. Confirm health and search queries after upgrades.

Alternatively, run `MIYAMI_IMAGE=miyami:1.0.0 MIYAMI_PULL=0 ./install.sh` to install an already-loaded release image directly. The standalone installer validates settings, creates a protected secret file for fresh installs, and restores the previous container if startup or health checks fail. Configure `MIYAMI_PORT`, `MIYAMI_BIND_ADDRESS`, `MIYAMI_NAME`, `MIYAMI_SETTINGS`, and `MIYAMI_ENV_FILE` for an independent deployment.

For the static binary, create a dedicated service user, copy the provided sample settings to `/etc/searxng/settings.yml`, and put a generated `SEARXNG_SECRET` in a mode-0600 `/etc/searxng/miyami.env`. The example [systemd service](../deploy/searxng-rs.service) uses `/opt/searxng-rs/searxng-rs` and binds loopback. Validate configuration with `searxng-rs --settings /etc/searxng/settings.yml --check` using the environment file through your service manager.
