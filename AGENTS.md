# AGENTS.md — SigmaOS-mkfifo

## Build & Test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

## Rules

- No unsafe code (`#![forbid(unsafe_code)]`).
- No hardcoded secrets — env vars or secret manager only.
- GPL-3.0-or-later. SigmaOS identity only; no upstream project references.
- Single `main` branch; feature branches only for work needing tests.
- Tests follow AAA pattern.
- Component manifest: `COMPONENT.toml`. Interconnect: `tools-sigmaos.sh`.
- NO DEMO & NO STUB — real working code only.
- Fidelity target: byte-identical observable behaviour vs the reference
  tool where applicable.

## Component notes

- mkfifo(1)-compatible FIFO creation
- Faithful port of GNU coreutils mkfifo.c + lib/modechange.c
  (mode_compile/mode_adjust: octal + [ugoa][+-=][rwxXstugo] symbolic
  modes), getopt_long "m:Z" emulation, --context optional arg with
  SELinux/SMACK probing, -m via mode_adjust + post-create lchmod
  (fchmodat AT_SYMLINK_NOFOLLOW with plain-chmod fallback).
- Differential contract: stdout/stderr/exit + resulting fifo modes
  byte-identical to GNU mkfifo 9.4.

## Repository Skill

- Read `.agents/skills/sigmaos-mkfifo-maintenance/SKILL.md` before changing code, tests, manifests, or documentation.
- Also load `~/.agents/skills/sigmaos-universal-component-maintenance/SKILL.md` (universal rules for all SigmaOS repos).
- Also load `~/.agents/skills/sigmaos-engineering-principles-extended/SKILL.md` (domain-specific rules).
- Also load `.agents/skills/sigmaos-debian-mint-parity/SKILL.md`, `.agents/skills/sigmaos-testing-and-verification/SKILL.md`, and `.agents/skills/sigmaos-docs-wiki-and-security/SKILL.md`.
