---
schema_version: "1.0"
id: ADR-0001
type: adr
title: Arquitectura híbrida Kotlin y Rust vía JNI directo sin transcodificación
summary: Vid2Local separa la UI Compose y el ciclo de vida Android (proceso :server con ForegroundService connectedDevice y SAF detachFd) del motor nativo Rust liblanstream.so (HTTP/1.1 estricto, pread64 256 KB, Virtual Fast-Start MP4 y Virtual VOD HLS v3) y cliente web ES5.
status: active
domain: architecture
tags: []
observed_at: 2026-12-30T17:39:03.546Z
valid_from: 2026-12-30T17:39:03.546Z
valid_until: null
source_phase: explore
source_commit: null
source_branch: null
source_change: null
author: agent
trust_level: human_verified
phase_visibility:
  - explore
  - propose
  - apply
  - verify
  - archive
  - reconcile
anchors: []
supersedes: []
superseded_by: null
links: []
---
