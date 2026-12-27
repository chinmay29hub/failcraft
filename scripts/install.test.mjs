import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";

const script = join(dirname(fileURLToPath(import.meta.url)), "..", "install.sh");
const os = { darwin: "darwin", linux: "linux" }[process.platform];
const arch = { x64: "amd64", arm64: "arm64" }[process.arch];
const archive = `failcraft_${os}_${arch}.tar.gz`;

let root;
let release;
let server;
let base;
let requests;

const sha = (p) => createHash("sha256").update(readFileSync(p)).digest("hex");

before(async () => {
  root = mkdtempSync(join(tmpdir(), "fc-install-"));
  release = join(root, "release");
  mkdirSync(release);
  const stage = join(root, "stage");
  mkdirSync(stage);
  writeFileSync(join(stage, "failcraft"), '#!/bin/sh\necho "failcraft version test"\n');
  chmodSync(join(stage, "failcraft"), 0o755);
  execFileSync("tar", ["-czf", join(release, archive), "-C", stage, "failcraft"]);
  writeFileSync(join(release, "checksums.txt"), `${sha(join(release, archive))}  ${archive}\n`);
  writeFileSync(join(release, "checksums.txt.sigstore.json"), "{}\n");
  server = createServer((req, res) => {
    requests.push(req.url);
    const m = req.url.match(/^\/(?:latest\/download|download\/[^/]+)\/([^/]+)$/);
    const file = m && join(release, m[1]);
    try {
      res.end(readFileSync(file));
    } catch {
      res.statusCode = 404;
      res.end();
    }
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  base = `http://127.0.0.1:${server.address().port}`;
});

after(() => {
  server.close();
  rmSync(root, { recursive: true, force: true });
});

// Runs install.sh in a fresh temp HOME; `fakes` maps a fakebin command name to its sh body.
async function run({ env = {}, fakes = {}, checksums } = {}) {
  requests = [];
  const home = mkdtempSync(join(root, "home-"));
  const fakebin = join(home, "fakebin");
  mkdirSync(fakebin);
  for (const [name, body] of Object.entries(fakes)) {
    writeFileSync(join(fakebin, name), `#!/bin/sh\n${body}\n`);
    chmodSync(join(fakebin, name), 0o755);
  }
  const original = readFileSync(join(release, "checksums.txt"));
  if (checksums !== undefined) writeFileSync(join(release, "checksums.txt"), checksums);
  try {
    // Async spawn: spawnSync would block the event loop that serves the fixture.
    const r = await new Promise((resolve) => {
      const child = spawn("sh", [script], {
        env: {
          FAILCRAFT_DOWNLOAD_BASE: base,
          FAILCRAFT_INSTALL_DIR: join(home, "bin"),
          HOME: home,
          PATH: `${fakebin}:/usr/bin:/bin`,
          ...env,
        },
      });
      let stdout = "";
      let stderr = "";
      child.stdout.on("data", (d) => {
        stdout += d;
      });
      child.stderr.on("data", (d) => {
        stderr += d;
      });
      child.on("close", (status) => resolve({ status, stdout, stderr }));
    });
    return { ...r, home, bin: join(home, "bin", "failcraft") };
  } finally {
    writeFileSync(join(release, "checksums.txt"), original);
  }
}

const exists = (p) => {
  try {
    statSync(p);
    return true;
  } catch {
    return false;
  }
};

test("install.sh parses under sh -n", () => {
  assert.equal(spawnSync("sh", ["-n", script]).status, 0);
});

test("installs the binary for this machine and verifies its checksum", async () => {
  const r = await run();
  assert.equal(r.status, 0, r.stderr);
  assert.ok(statSync(r.bin).mode & 0o111);
  assert.equal(execFileSync(r.bin, { encoding: "utf8" }).trim(), "failcraft version test");
  assert.match(r.stdout, /cosign not found; verified the SHA-256 checksum only\./);
  assert.ok(requests.every((p) => p.startsWith("/latest/download/")));
});

test("pins a version", async () => {
  const r = await run({ env: { FAILCRAFT_VERSION: "v1.2.3" } });
  assert.equal(r.status, 0, r.stderr);
  assert.ok(requests.length > 0);
  assert.ok(requests.every((p) => p.startsWith("/download/v1.2.3/")));
});

test("refuses a malformed version", async () => {
  const r = await run({ env: { FAILCRAFT_VERSION: "v1;rm" } });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /FAILCRAFT_VERSION/);
  assert.equal(requests.length, 0);
});

test("refuses a tampered archive and installs nothing", async () => {
  const r = await run({ checksums: `${"0".repeat(64)}  ${archive}\n` });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /checksum mismatch/);
  assert.ok(r.stderr.includes(archive));
  assert.equal(exists(r.bin), false);
});

test("refuses a missing checksum line", async () => {
  const r = await run({ checksums: `${"0".repeat(64)}  other.tar.gz\n` });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /no checksum/);
  assert.equal(exists(r.bin), false);
});

test("refuses a plain-http base that is not loopback", async () => {
  const r = await run({ env: { FAILCRAFT_DOWNLOAD_BASE: "http://example.com/r" } });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /https/);
  assert.equal(requests.length, 0);
});

test("refuses look-alike loopback bases", async () => {
  for (const base of [
    "http://localhost.evil.com/r",
    "http://localhost:x@evil.com/r",
    "http://127.0.0.1:80@evil.com/r",
  ]) {
    const r = await run({ env: { FAILCRAFT_DOWNLOAD_BASE: base } });
    assert.equal(r.status, 1, base);
    assert.match(r.stderr, /FAILCRAFT_DOWNLOAD_BASE must/, base);
  }
  assert.equal(requests.length, 0);
});

test("verifies the cosign bundle when cosign is present", async () => {
  const argvFile = join(root, "cosign-argv");
  const r = await run({ fakes: { cosign: `printf '%s\\n' "$@" > '${argvFile}'` } });
  assert.equal(r.status, 0, r.stderr);
  const argv = readFileSync(argvFile, "utf8").split("\n");
  assert.ok(argv.includes("verify-blob"));
  assert.ok(argv.includes("--bundle"));
  const val = (flag) => argv[argv.indexOf(flag) + 1];
  assert.equal(val("--certificate-oidc-issuer"), "https://token.actions.githubusercontent.com");
  assert.equal(
    val("--certificate-identity-regexp"),
    "^https://github.com/chinmay29hub/failcraft/\\.github/workflows/release\\.yml@refs/tags/v",
  );
  assert.ok(exists(r.bin));
});

test("fails when cosign rejects the bundle", async () => {
  const r = await run({ fakes: { cosign: "exit 1" } });
  assert.equal(r.status, 1);
  assert.equal(exists(r.bin), false);
});

test("rejects an unsupported OS", async () => {
  const r = await run({ fakes: { uname: "echo SunOS" } });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /unsupported OS: SunOS/);
  assert.match(r.stderr, /WSL2/);
});

test("rejects an unsupported CPU", async () => {
  const r = await run({ fakes: { uname: 'case "$1" in -s) echo Linux;; *) echo armv7l;; esac' } });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /unsupported CPU: armv7l/);
});
