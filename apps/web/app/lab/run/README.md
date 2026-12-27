# app/lab/run

`page.tsx` - decodes a base64url `RunRequest` from the fragment, runs it, and renders status plus the event and result hashes. The determinism e2e feeds it every case from `testdata/goldens/` in each browser and compares the hashes. Keep its output text stable; the test reads it.
