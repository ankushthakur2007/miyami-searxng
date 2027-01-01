# Benchmarks

## Python SearXNG comparison

Measured January 2, 2027 on the same four-core, 7.6 GiB host and public IP. The Rust service was miyami 1.0.0. The Python reference ran the upstream SearXNG web application in the local `searxng-api` service container.

The benchmark sent eight fixed queries twice to both services. It also sent ten concurrent copies of one query to each service. Median latency is calculated over the 16 sequential requests. Memory is the Docker container usage sampled after the run. Image sizes are the local Docker image sizes reported by `docker image inspect`.

| Metric | miyami | Python SearXNG service |
| --- | ---: | ---: |
| Median search latency | 0.99 s | 1.35 s |
| Mean search latency | 1.31 s | 1.65 s |
| 10 concurrent searches | 1.53 s | 6.73 s |
| Container memory after run | 16.9 MiB | 264.6 MiB |
| Docker image size | 55.9 MB | 1,402 MB |
| Mean results per query | 114.6 | 9.5 |
| HTTP or transport errors | 0 | 0 |

The measured Python service container also runs its FastAPI wrapper and Valkey. The Rust image contains the search server. Their configurations differ, with 21 versus 80 engines configured and 8–10 versus 10 general engines. Provider timeouts and blocks also differed during the run. Result counts and live search latency therefore describe this host and run, not a controlled measure of provider coverage or a guarantee for other networks.

The benchmark probed miyami through localhost and the Python SearXNG service from inside its container because its port is not published. The Python probe avoids a host-to-container hop, so this path difference favors the Python result in the latency comparison. The 10-request burst sends the same query to each service. Container memory is a single post-run sample, not a peak measurement.
