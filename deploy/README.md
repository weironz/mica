# Deploying Mica

| Directory | For | Guide |
|---|---|---|
| [`docker/`](docker) | Docker Compose: one server, or behind Traefik | [Deployment](../docs/ops/deploy.md) |
| [`kubernetes/`](kubernetes) | Kubernetes, with Helm | [Kubernetes](../docs/ops/kubernetes.md) (Chinese) |
| [`binary/`](binary) | Linux without Docker: systemd and nginx | [Short, in English](binary/README.md) · [Full, in Chinese](../docs/ops/binary.md) |

`docker/` also holds what the images are built from (`Dockerfile.*`, `nginx.conf`) and
two optional stacks, `traefik/` and `monitoring/`. The binary package uses the same
`nginx.conf`, adapted by [`scripts/package-server.sh`](../scripts/package-server.sh).

`web/` and `prebuilt/` appear here during builds and are not in Git.

Up to 0.15.27 the files of `docker/` were directly in this directory, and the chart was
in `helm/mica`. If you start Compose from a checkout, read
[this note](../docs/ops/deploy.md#running-compose-from-a-checkout) before you update it.
