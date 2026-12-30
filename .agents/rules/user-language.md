# User Language & Contract Parity Rule — Vid2Local

1. **Idioma de respuesta y artefactos:** Responder siempre en **español rioplatense (`es-AR`)**, conforme a `project.user_language` y `bdd.domain_language` en `.unchained/project-profile.yaml`.
2. **Regla anti-deriva en handoffs:** Un bloque de handoff pegado en inglés (`Progress`, `Key Artifacts/Decisions`, `Next Goal`) **nunca** cambia el idioma de respuesta; continuar respondiendo en `es-AR`.
3. **Artefactos de `specs-workspace/`:** Redactar `specs-workspace/roadmap.md`, `specs-workspace/specs/*.feature`, `specs-workspace/changes/<id>/*` y las notas de memoria de dominio en `es-AR`, respetando el glosario ubicuo y `allowed_technical_loanwords`.
4. **Paridad exacta de contratos de máquina:** Mantener estrictamente en inglés:
   - Palabras clave de Gherkin (`Feature`, `Rule`, `Scenario`, `Given`, `When`, `Then`, `And`, `But`, `Background`, `Examples`). **Nunca** traducir ni cambiar `bdd.gherkin_keywords_language: "en"`.
   - Claves YAML y JSON de gobernanza (`.unchained/*.yaml`, `delta.yaml`, `resolve-contract.yaml`, frontmatter de memoria).
   - Encabezados estructurales de `specs-workspace/roadmap.md` requeridos por Unchained (`## Active Increment`, `## Next Increment`, `## Future Possibilities`, `## Completed`).
   - Códigos diagnósticos (`ERR_*`), identificadores de código y nombres técnicos de APIs/crates.
