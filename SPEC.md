# Halfcut Technical Specification (`SPEC.md`)

**Status**: v0.2 — Cross-Platform Pure Rust 2024 + `Galois-03a` Edition (2026-12-20)  
**Runtime Stack**: Zero-dependency Rust 2024 (`Windows TSF` + `Linux` + `halfcutd` shared daemon, AVX2 / FMA + scalar fallback)  
**Training Stack**: Project Galois `galois_03a` (`CUDA` + `RC-Muon` + `.hcpt` binary export)

---

## 1. Design Goals

1. **Single-Stage Neural Conversion (No Static Dictionary or BPE)**: Convert raw ASCII keystroke streams directly into valid UTF-8 Japanese + English + code text with zero `U+FFFD` via an 8-state RFC-3629 `Utf8Dfa`.
2. **Continuous Vowel-Omission & Typo Spectrum**: Handle pure consonant skeletons (`kntw` → `こんにちは`), partial vowel omission (`hontn`), full romaji (`konnichiha`), adjacent-key QWERTY typos, and inline code identifiers in a single unified stream.
3. **App-Wide $O(1)$ Session Memory (`halfcutd`)**: A thin OS frontend (`halfcut-win-tsf` COM DLL on Windows, `halfcut-linux-bridge` on Linux) talks over framed local IPC (`halfcut-ipc`) to one per-user resident `halfcutd` daemon. Proper nouns and identifiers typed in one window are immediately available in every other app via 128-slot `U-MES-KV` and `ZBT` zero-backprop plasticity.
4. **Sub-10ms CPU Keystroke Latency (`Galois-03a`)**: Differentiated from `Galois-03` by stripping heavy `Bi-UICE` bidirectional block diffusion while preserving the causal `2-Tier Plan-A` backbone (`ByteWing` × `WordTrunk`), `GOPA` multi-hypothesis `Spin(4)` operators + fast rewind, `ARL` adaptive early-exit loops, and `ZBT` online adaptation.

---

## 2. Byte-Stream Protocol (`256`-Byte Unified Vocabulary)

To stay 100% tensor-shape compatible with `Galois-02` / `Galois-03` (`byte_emb [256, d_byte]` and `16 × 16` Nibble Head) for seamless warm-start and zero-overhead UTF-8 DFA masking, Halfcut maps its 4 control markers to ASCII C0 Information Separator bytes (`0x1C..=0x1F`):

| Byte | Constant | Symbol | Role |
| :---: | :--- | :---: | :--- |
| `0x1C` | `TOK_IN` | `<IN>` | Marks start of an uncommitted raw keystroke span |
| `0x1D` | `TOK_OUT` | `<OUT>` | Marks start of the converted UTF-8 Japanese/EN output span |
| `0x1E` | `TOK_COMMIT` | `<COMMIT>` | Confirms converted span and triggers optional `ZBT` online consolidation |
| `0x1F` | `TOK_ALT` | `<ALT>` | Requests next-best alternative candidate under the active `<IN>` span |
| `0x09, 0x0A, 0x20..=0x7E, 0x80..=0xF4` | — | UTF-8 Byte | Printable ASCII / whitespace / valid multi-byte UTF-8 payload |

### Streaming Session Format

```text
<IN>kntw<OUT>こんにちは<COMMIT><IN>galois no kensho<OUT>Galoisの検証<COMMIT>...
```

- **Snapshot & Zero-Drift Rewind**: `halfcut-engine` snapshots the fixed-size `SessionState` at each `<COMMIT>`. Keystrokes or `Backspace` inside an uncommitted `<IN>` span restore or advance from the committed snapshot in $O(1)$ without mutating long-term session memory until `<COMMIT>`.
- **Span-Masked Training Loss**: During `galois_03a` training, `<IN> ... <OUT>` drives causal state with loss weight `0.0`, while `<OUT> ... <COMMIT>` receives loss weight `1.0`.

---

## 3. Differentiated Architecture (`Galois-03a`)

`Galois-03a` specializes `Galois-03` (`src/next/galois_03a/` in Project Galois) for causal streaming IME inference:

1. **Removed from `Galois-03`**: Axis 2 (`Bi-UICE` 32-word block bidirectional diffusion sweep and `ParallelWordSurfaceDiffuser`).
2. **Retained & Specialized**:
   - **`ByteWing` (`d_byte`)**: Raw byte embeddings + short-window causal `LocalSwaBlock` (`win=4` left, `win=6` right) + self-synchronizing FNV-1a `SubwordCutter` (`1..=9 B/word`) + Delayed 128-slot `U-MES-KV` copy bridge + 3-byte prefix + 4-order causal byte `Engram` (`N=2,3,4,6`, `4096` slots) + `16 × 16` Nibble + `Utf8Dfa` head.
   - **`WordTrunk` (`d_trunk`)**: Quaternion-sphere word fibers `(S^3_2)^B` + `Spin-VO-RoPE` causal SWA `Prelude` / `Coda` + weight-tied `LoopedCoreBlock` (4-expert shared-bank `MES-MoE` + `QAKS`).
   - **Axis 1 (`GOPA`)**: `K_hyp = 4` `Spin(4)` `GaugeOperatorHead` (`w_op`, `gamma`, `w_pi`, `w_ver`) for multi-hypothesis candidate branching and reversible bank rewind.
   - **Axis 3 (`ZBT`)**: Zero-backprop Clock-1 low-rank fast adapters (`Delta W = A B^T` projected into `null(P^T)` via factored `NS5`) updated on `<COMMIT>` so session vocabulary adapts with zero core-grammar drift.
   - **Axis 4 (`ARL`)**: Write-on-ready dual-state bus + reducible-loss router allowing `R = 1` early exit on unambiguous clauses and `R = 2..=R_max` loops on ambiguous consonant skeletons.

---

## 4. `.hcpt` Binary Checkpoint Wire Format (`HCPT03A1`)

All integers and floats are Little-Endian:

1. `magic`: `[u8; 8]` = `b"HCPT03A1"`
2. `version`: `u32` = `1`
3. `flags`: `u32` = `0`
4. `step`: `u64`
5. `val_bpb`: `f64`
6. `preset`: `u32` byte length + UTF-8 bytes
7. `arch_u32`: 20 `u32` fields in exact order:
   `d_byte, h_byte, ffn_byte, n_byte_left, n_byte_right, d_trunk, h_trunk, h_mem, ffn_outer, ffn_core, n_prelude, n_core, n_coda, default_loops, swa_trunk, k_hyp, r_prot, r_fast, arl_r_bridge, arl_r_max`
8. `arch_f32`: 2 `f32` fields: `rope_base, dfa_penalty`
9. `n_tensors`: `u32`, followed by `n_tensors` records:
   - `name`: `u32` byte length + UTF-8 bytes
   - `ndim`: `u32`, followed by `ndim` × `u64` dimensions
   - `dtype`: `u8` (`0` = `F32`, `1` = `BF16`, `2` = `I8RowScale` where 2D `[rows, cols]` stores `rows × f32` LE scales followed by `rows × cols` `i8` values)
   - `data_len`: `u64`, followed by `data_len` raw payload bytes
10. `footer_fnv1a64`: `u64` FNV-1a (`offset = 0xcbf29ce484222325`, `prime = 0x100000001b3`) over all preceding bytes from offset `0`.

---

## 5. Offline Data Pipeline (`tools/halfcut-datagen`)

Strictly built from permissively licensed open UTF-8 corpora (e.g. `FineWeb-2 JA` + open code/Markdown, zero closed-LLM synthetic distillation) via deterministic morphological reading alignment (`lindera` IPADIC) + stochastic input corruption:
- `20%` standard full romaji
- `35%` partial vowel drop (`30%–80%` non-initial vowel deletion)
- `30%` pure consonant skeleton (with optional `n`/`q`/`x` aliases)
- `15%` physical QWERTY adjacent-key substitution / transposition / double-tap noise
- Inline ASCII/identifier pass-through spans.
