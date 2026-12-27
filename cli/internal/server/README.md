# server - local API and lab UI host

`New(Options)` returns the handler behind `failcraft up` and `failcraft ui`; `Listen(port)` binds loopback. It serves the embedded static UI at `/` and the API under `/api/`.

| File | What |
| --- | --- |
| `server.go` | `Options`, `StackView`/`ServiceView`, `RunFunc`; routes `GET /api/session`, `POST /api/runs`, `GET /api/runs`, `GET /api/runs/{id}/events`, `POST /api/runs/{id}/cancel`, `GET /api/runs/{id}/file` |
| `auth.go` | `NewSecret`, session cookie (`CookieName(port)`), URL-token exchange, Host/Origin and CSRF checks |
| `hub.go` | One active run at a time; keeps update histories of recent runs and fans them out |

## Hardening contract (do not weaken)

Loopback only; per-session URL token traded for a cookie; Host and Origin checked; never any CORS headers; CSRF header on every state-changing call; unknown `/api/` paths 404 rather than reaching the UI.

`failcraft ui --dev-ui http://127.0.0.1:3000` fronts the Next dev server.

```sh
cd cli && go test -race ./internal/server
```
