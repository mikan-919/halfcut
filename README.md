# Halfcut

**Halfcut** is a tokenizer-free, $O(1)$-memory neural Japanese IME written in **zero-dependency Rust 2024** for **Windows (TSF)** and **Linux (Fcitx5 / IBus / CLI)**, powered by the **Project Galois `Galois-03a` (`2-Tier Plan-A ByteWing × Looped WordTrunk` + `GOPA` + `ZBT` + `ARL`)** causal sequence architecture.

> **Name**: *Halfcut* — cutting keystrokes roughly in half via consonant-first / vowel-optional typing, and cutting away the legacy IME stack (no BPE tokenizer, no static dictionary trie, zero external runtime crates in the core engine and daemon).

## Core Thesis

Conventional Japanese IMEs (and two-stage neural rerankers) rely on a static dictionary + lattice beam search followed by a fixed-window BPE model. Halfcut replaces the entire pipeline with a **single-stage, constant-memory UTF-8 byte-stream neural engine** shared across all applications via a lightweight resident session daemon (`halfcutd`):

1. **Continuous Vowel-Omission & Noise-Tolerant Input**: Type pure consonant skeletons (`kntw` → `こんにちは`), opportunistic vowel shortcuts (`hontn` → `本当に`), standard romaji, adjacent-key typos, or inline English/code identifiers in one unified stream without mode toggles.
2. **Galois `Galois-03a` $O(1)$ Causal Architecture**:
   - **8-State RFC-3629 `Utf8Dfa` + Self-Synchronizing Subword Cutter**: Tokenizer-free UTF-8 byte-level decoding (`1..=9 B/word`, `0%` phase drift, `0` `U+FFFD` by construction).
   - **`2-Tier Plan-A` (`ByteWing` × `WordTrunk`)**: Causal 4-order byte Engram + tight local SWA + delayed 128-slot `U-MES-KV` exact copy bridge paired with a weight-tied 4-expert shared-bank `MES-MoE` trunk.
   - **`GOPA` + `ARL` + `ZBT` Integration**: Multi-hypothesis `Spin(4)` gauge operators (`GOPA`) with `< 20 µs` undo rewind for live key edits and `<ALT>` candidates; adaptive reasoning loops (`ARL`) for fast `R=1` easy conversions; and zero-backprop 3-clock nullspace plasticity (`ZBT`) that learns proper nouns and code identifiers upon `<COMMIT>` across all apps in the session without grammar drift.
3. **Thin OS Frontends + Shared Resident Daemon (`halfcutd`)**:
   - **Windows**: Ultra-thin in-process TSF COM DLL (`halfcut-win-tsf`) forwards keystrokes over low-latency framed IPC (`halfcut-ipc`) to one per-user `halfcutd` process—so session memory (`U-MES-KV` + `ZBT`) is shared live across browser, editor, and terminal without duplicating model weights.
   - **Linux & CLI**: `halfcut-linux-bridge` (Fcitx5 / IBus / JSON-line adapter) and `halfcut` CLI (`convert`, `bench`, `verify`).
   - **GPU Training (`galois_03a` in Project Galois)**: Trained on CUDA (`RC-Muon` + WSD + span-masked `<OUT>..=<COMMIT>` cross-entropy, with optional warm-start from `Galois-02/03` checkpoints) and exported to `.hcpt` (`HCPT03A1`, FP32 / BF16 / row-wise INT8).

## Repository Layout

```text
Halfcut/
├── Cargo.toml                  # Zero-dep Rust 2024 workspace
├── README.md
├── SPEC.md                     # Architecture, byte protocol, and .hcpt spec
├── crates/
│   ├── halfcut-dfa/            # 8-state RFC-3629 UTF-8 DFA, SubwordCutter & byte framing
│   ├── halfcut-format/         # .hcpt (HCPT03A1) & .hczbt checkpoint/delta codec
│   ├── halfcut-tensor/         # Scalar + runtime AVX2/FMA SIMD tensor & Spin(4) kernels
│   ├── halfcut-engine/         # Galois-03a O(1)-memory CPU streaming inference & ZBT engine
│   ├── halfcut-ime/            # IME session state machine, candidate beam & live rewind
│   ├── halfcut-ipc/            # Cross-platform low-latency framed binary IPC protocol
│   ├── halfcutd/               # Per-user resident session daemon sharing MES-KV & ZBT state
│   ├── halfcut-win-tsf/        # Thin Windows TSF (Text Services Framework) COM frontend
│   ├── halfcut-linux-bridge/   # Linux Fcitx5 / IBus / line-RPC bridge client
│   └── halfcut-cli/            # `halfcut` CLI (`convert`, `bench`, `verify`)
└── tools/
    └── halfcut-datagen/        # Standalone offline kanji->romaji & corruption dataset builder
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
