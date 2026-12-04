# Fungram API Project Rules

## Git Workflow
- Always commit changes to a `feat/*` branch (currently `feat/fungram-api`), never directly to `main` or `master`.
- Never run `git push`; leave pushing to the user.

## API Conventions
- Mount all API endpoints under `/api/v2/*` (except `GET /health`).
- Return errors using the standard JSON envelope: `{"error": {"code": "...", "message": "...", "details": {...}}}`.

## Windows Build & Test Environment
- Prepend `C:\Users\Lenovo\.cargo\bin` to `PATH` and initialize MSVC via `vcvars64.bat` when running `cargo`.
- Run `cargo test --tests` if `target\debug\fungram-api.exe` is locked by a running dev server.
