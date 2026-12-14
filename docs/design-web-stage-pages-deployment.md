# Web Stage & Docs GitHub Pages Deployment Surface

> **Retired 2026-12-13 (web-death C1/C4):** `apps/stage-web` and `.github/workflows/deploy-frontends.yml` were deleted. The commands below are retained as the historical deployment record only; do not run them. The sole live renderer is the Flutter app (`apps/flutter`).

## 1. Overview & Topology

AIRI hosts both its public documentation and a live client of **Web Stage** on GitHub Pages from a unified static bundle.

| Surface | Public URL | Build Source | Subpath / Base URL |
| :--- | :--- | :--- | :--- |
| **AIRI Web Stage** | `https://<owner>.github.io/<repo>/web-stage/` (e.g. `https://dasilva333.github.io/airi/web-stage/`) | `apps/stage-web/` (Vue 3 + Vite) | `BASE_URL=/airi/web-stage/` |

---

## 2. Architecture & Subpath Resolution

### Dynamic `BASE_URL` in `apps/stage-web`
To ensure `apps/stage-web` works seamlessly across different deployment targets (root `/` for local dev/Docker vs `/airi/web-stage/` for GitHub Pages):
1. **`apps/stage-web/vite.config.ts`**:
   Configured with dynamic base URL support:
   ```typescript
   // vite.config.ts
   export default defineConfig({
     base: env.BASE_URL || '/',
   })
   ```
2. **`apps/stage-web/src/main.ts`**:
   Vue Router history is initialized with the injected base path:
   ```typescript
   export const router = createRouter({
     routes: routeRecords,
     history: createWebHistory(import.meta.env.BASE_URL),
   })
   ```

### Bundling Pipeline
When published:
1. `apps/stage-web/` builds with `BASE_URL=/airi/web-stage/` to `apps/stage-web/dist/`
2. `apps/stage-web/dist/` is uploaded as the GitHub Pages artifact.

---

## 3. GitHub Actions Workflow (`.github/workflows/deploy-frontends.yml`)

The workflow triggers on pushes to `main` touching `docs/**`, `apps/stage-web/**`, `packages/**`, or manually via `workflow_dispatch`.

```yaml
name: 'Deploy: Frontends (Docs & Web Stage)'

on:
  push:
    branches: [main]
    paths:
      - 'docs/**'
      - 'apps/stage-web/**'
      - 'packages/**'
      - '.github/workflows/deploy-frontends.yml'
  workflow_dispatch:
```

Key build steps in the workflow (historical, deleted):
- Installed the JS workspace, built packages, built Stage-Web with `BASE_URL=/airi/web-stage/`, and deployed to GitHub Pages via `actions/deploy-pages@v4`.

---

## 4. Local Build & Verification Shortcuts

Historically, `build:pages` / `build:web:pages` built the packages and web-stage for the Pages subpath. Those scripts were deleted with the JS toolchain (wave55, 2026-12-14); there is no replacement, and no Web Stage Pages deployment exists.

### Triggering Manual CI Deployment
```bash
gh workflow run deploy-frontends.yml --repo dasilva333/airi
```

---

## 5. Repository Metadata
The repository's homepage link is configured to direct visitors to the Web Stage deployment:
```bash
gh repo edit dasilva333/airi --homepage "https://dasilva333.github.io/airi/web-stage/"
```
