# Git Branch Workflow Rule — Vid2Local

Estrategia aprobada: **trunk-based ligero** sobre la rama principal `main` (sin requerir PR remoto por cada cambio).

1. **Ramas cortas locales desde `main`:** Todo cambio no trivial se desarrolla en una rama local de vida corta creada desde `main`:
   - `feat/<slug>` para funcionalidades o incrementos de roadmap.
   - `fix/<slug>` para correcciones regulares.
   - `chore/<slug>` para mantenimiento, tooling o dependencias.
   - `docs/<slug>` para documentación.
   - `hotfix/<slug>` para mitigaciones urgentes de Carril 0 (debe incluir el trailer `needs-spec-reconcile` en el commit y reconciliarse con `/spec-reconcile` en `<24h`).
2. **Merge directo condicionado a gates verdes:** Integrar a `main` (fast-forward o squash) **únicamente** después de que todos los gates aplicables de Unchained salgan con código `0`: `unchained tamper-check`, `unchained check-invariants`, `unchained lint specs-workspace/specs --corpus`, `unchained unlock` (si hubo lock de `apply`) y `unchained archive <change-id> --dry-run` limpio.
3. **Prohibiciones:**
   - **Nunca** commitear trabajo de funcionalidades directamente sobre `main`.
   - **Nunca** ejecutar `git push --force` sobre `main`.
   - Antes de mergear a `main`, verificar que `.unchained/.cache/` vuelva a estar ignorado en `.gitignore` (sin `#` de comentario) y no queden archivos de caché rastreados.
4. **Commits convencionales:** Usar prefijos convencionales claros (`feat:`, `fix:`, `chore:`, `docs:`, `test:`, `refactor:`).
5. **Push obligatorio en cada handoff:** Antes de emitir cualquier bloque de handoff para `/clear` o continuación en otra sesión, commitear y ejecutar `git push` de la rama activa hacia `origin` (sin `--force`), asegurando sincronización remota para sesiones aisladas/cloud.
