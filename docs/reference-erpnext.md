# The reference ERPNext (running copy)

ERPNext runs locally so ERPCraft can be compared with it: the web app, its REST API and its reports, for differential tests. Its source, which ERPCraft ports from, is at `../erpnext` (see the porting rules in `CLAUDE.md`).

| What | Where |
|---|---|
| Web app | http://127.0.0.1:8090 (this PC only; 8080 is taken by another service) |
| REST API | http://127.0.0.1:8090/api/ (`/api/method/ping` answers `pong`) |
| Version | `frappe/erpnext:v16.63.0` images, MariaDB 11.8, from frappe_docker's `pwd.yml` |
| Set-up files | `../frappe_docker` (MIT, deployment files only) + our `erpcraft-local.override.yml` |
| Sign-in | The test Administrator account created by `pwd.yml` (see its `--admin-password`). Local test data only |
| Docker | Docker Desktop, compose project `erpnext-ref`, data in Docker volumes |

## Start, stop, reset

Docker Desktop must be running. Plain `docker` commands reach it (context `desktop-linux`). A window opened before 2026-12-09 may still carry an old `DOCKER_HOST` pointing at Podman: open a new window, or run `Remove-Item Env:DOCKER_HOST` in it.

Start (from `../frappe_docker`):

```powershell
docker compose -p erpnext-ref -f pwd.yml -f erpcraft-local.override.yml up -d
```

Stop, keeping the data:

```powershell
docker compose -p erpnext-ref -f pwd.yml -f erpcraft-local.override.yml stop
```

Delete everything, data included, to start fresh (cannot be undone):

```powershell
docker compose -p erpnext-ref -f pwd.yml -f erpcraft-local.override.yml down -v
```

## Rules

- Never put real company data, customer data or real credentials into it.
- Never expose it on the network: the override binds it to 127.0.0.1.
- Differential tests drive it through its REST API with an API key made for the test Administrator, kept outside the repository.
