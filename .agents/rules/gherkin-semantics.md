# Gherkin Semantics & BDD Alignment Rule — Vid2Local

1. **Única fuente de especificaciones vivas:** Todos los archivos `.feature` viven en `specs-workspace/specs/`. **Prohibido** crear una carpeta paralela `features/` desincronizada.
2. **Alineación del runner BDD:** El harness de aceptación en Rust (`cucumber-rs` en `**/tests/bdd.rs` y `**/tests/bdd/**/*.rs`) debe leer directamente desde `specs-workspace/specs/`.
3. **Idioma y glosario:** Mantener keywords Gherkin en inglés (`Feature`, `Rule`, `Scenario`, `Given`, `When`, `Then`, `And`, `But`, `Background`, `Examples`) y prosa de dominio en `es-AR` alineada con `bdd.ubiquitous_glossary` y `bdd.allowed_technical_loanwords` de `.unchained/project-profile.yaml`.
4. **Comportamiento observable declarativo:** Describir contratos y resultados observables (códigos HTTP, respuestas Range, selección de modo Direct Play/remux, emisión de `ERR_*`, eventos de telemetría), evitando detalles internos de implementación o secuencias de clics innecesarias.
5. **Trazabilidad y reutilización de pasos:**
   - Etiquetar cada escenario con un tag único `@sc-<slug>-<nn>`.
   - Antes de redactar pasos nuevos, consultar `unchained steps --format json` para evitar duplicados o casi-duplicados (umbral `0.85`).
   - Validar siempre con `unchained lint specs-workspace/specs --corpus` antes de cerrar cambios.
