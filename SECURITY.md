# Security policy

## Reporting a vulnerability

Please **do not open a public issue** for a security problem.

Report it privately through GitHub: open the repository's **Security** tab and choose **Report a vulnerability** (a private security advisory). Include what you found, how to reproduce it, and the version or commit you tested.

You can expect an acknowledgement within a few days. Failcraft is maintained on a best-effort basis, so there is no guaranteed fix time, but a confirmed vulnerability is handled before feature work. We will credit you in the advisory unless you ask us not to.

## Supported versions

Failcraft is early (engine 0.1.0) and no binaries are published yet. Only the latest commit on `main` is supported.

## What is in scope

- **The local API** that `failcraft up` and `failcraft ui` start: its loopback-only listener, session token, Host and Origin checks and CSRF protection.
- **Real mode safety rules:** Failcraft must only touch your local Docker or its own `kind-failcraft-*` cluster. Anything that makes it use an ambient kubeconfig, a remote cluster, or a database schema other than `failcraft_flashsale` is a vulnerability.
- **The browser app:** cross-site scripting, unsafe handling of imported run files or `#d=` share links, and framing rules (only `/embed/` may be framed).
- **The installer** (`install.sh`) and release artefacts: checksum or signature verification bypasses.

## What is out of scope

- Findings that need an already-compromised machine or a malicious local user.
- The stack admin endpoints being unauthenticated: they are bound to random loopback ports by design and documented as such.
- Denial of service by running a very large simulation in your own browser.
- Vulnerabilities in a dependency with no way to exploit them through Failcraft. Please report those upstream.
