# Halfcut

**Halfcut** is a tokenizer-free, $O(1)$-memory neural Japanese IME written in **zero-dependency Rust 2024** for **Windows 10/11 (TSF)** and **Linux (Fcitx5 / IBus / CLI)**, powered by the **Project Galois `Galois-03a` (`2-Tier Plan-A ByteWing × Looped WordTrunk` + `GOPA` + `ZBT` + `ARL`)** causal sequence architecture.

> **Name**: *Halfcut* — cutting keystrokes roughly in half via consonant-first / vowel-optional typing, and cutting away the legacy IME stack (no BPE tokenizer, no static dictionary trie, zero external runtime crates in the core engine, daemon, and Windows TSF DLL).

## Core Thesis

Conventional Japanese IMEs (and two-stage neural rerankers) rely on a static dictionary + lattice beam search followed by a fixed-window BPE model. Halfcut replaces the entire pipeline with a **single-stage, constant-memory UTF-8 byte-stream neural engine** shared across all applications via a lightweight resident session daemon (`halfcutd`):

1. **Mode-less JP/EN + Flicker-Free Live Kanji Conversion + Vowel-Optional Shorthand Lattice + Forced Kana/English Keys**:
   - **Automatic JP/EN Recognition (`自動日英認識`)**: Type inline English words, multi-word English sentences (`I want to go`, `git commit --amend`), URLs, CLI flags, `camelCase`, and mixed Japanese clauses (`kyouhagoogledekensaku` → `今日はgoogleで検索`, `ashitanomeetingwotsuika` → `明日のmeetingを追加`) without toggling `半角/全角`.
   - **Flicker-Free Live Kanji Conversion (`ライブ変換`)**: Automatically converts Japanese clauses (`>= 2` morae) while typing using an exact-reading Mozc OSS + SCOWL (`HCDICT02`) Viterbi/A* lattice reranked by `Galois-03a` with consonant-tail hold, prefix hysteresis, and `O(1)` per-chunk score caching (`Enter` commits directly; `Esc` steps back to Hiragana; toggleable live from the Windows System Tray).
   - **Partial & Full Vowel-Omission Shorthand Lattice**: Expands both partial vowel-dropped sentences (`anmrsgkhni` → `あんまりすごくはない`, `knnchwa` → `こんにちは`, `tkyo` → `東京`) and pure consonant skeletons (`nhng` → `日本語`, `rgt` → `ありがとう`) directly over the sorted Mozc reading buckets (`0 B` extra dictionary size) + `Galois-03a` reranking, with zero raw-ASCII consonant leakage.
   - **SKK / Google Japanese Input `z`-Prefix Arrow & Symbol Shortcuts**: Type `zh` (`←`), `zj` (`↓`), `zk` (`↑`), `zl` (`→`), `z[` (`『`), `z]` (`』`), `z,` (`‥`), `z.` (`…`), `z/` (`・`), `z-` (`〜`) directly (with `⇒`/`【`/`…` variants on `Space`).
   - **Forced Kana / Forced Japanese / Forced English Conversion**: Mid-composition `半角/全角` (`Alt + ~`) flips the active preedit between Japanese (`かな・漢字`) and raw ASCII without cancelling composition; `F6` / `Ctrl + J` / `かな` locks forced Hiragana (`強制かな変換`); `F7` / `Ctrl + K` locks full-width Katakana; `F8` / `Ctrl + O` locks half-width Katakana; `F9` / `Ctrl + L` locks full-width ASCII; `F10` / `無変換` / `Ctrl + ;` / `Ctrl + T` locks forced half-width English (`強制英字変換`); and `変換` forces Japanese Kana-Kanji conversion on ambiguous words (all teaching ZBT episodic memory upon `Enter` commit).
   - **Double-Tap `Ctrl` Inline Correction & Feedback Box (`Ctrl` 2回押しインライン訂正・即時学習)**: Double-tapping `Ctrl` during active composition opens a floating input box directly beside the caret where you can edit, paste, or convert the exact target surface; pressing `Enter` commits the corrected text into the host application while immediately persisting the `(reading → surface)` feedback into both the Mozc lattice user lexicon (`user_lexicon.tsv`) and `Galois-03a` ZBT (`user_zbt.hczbt`), while `Esc` cancels and restores your preedit.
2. **Galois `Galois-03a` $O(1)$ Causal Architecture**:
   - **8-State RFC-3629 `Utf8Dfa` + Self-Synchronizing Subword Cutter**: Tokenizer-free UTF-8 byte-level decoding (`1..=9 B/word`, `0%` phase drift, `0` `U+FFFD` by construction).
   - **`2-Tier Plan-A` (`ByteWing` × `WordTrunk`)**: Causal 4-order byte Engram + tight local SWA + delayed 128-slot `U-MES-KV` exact copy bridge paired with a weight-tied 4-expert shared-bank `MES-MoE` trunk.
   - **`GOPA` + `ARL` + `ZBT` Integration**: Multi-hypothesis `Spin(4)` gauge operators (`GOPA`) for `<ALT>` candidates; adaptive reasoning loops (`ARL`); and zero-backprop 3-clock nullspace plasticity (`ZBT`) that learns proper nouns and code identifiers upon `<COMMIT>` across all apps in the session without grammar drift (`2.35 MiB` constant $O(1)$ session state for `mini-8m`).
3. **Thin OS Frontends + Shared Resident Daemon (`halfcutd`)**:
   - **Windows 10/11**: Zero-dependency in-process TSF COM DLL (`halfcut_win_tsf.dll`: `ITfTextInputProcessorEx`, `ITfKeyEventSink`, `ITfEditSession`, non-activating GDI candidate popup, lazy `halfcutd.exe` auto-launcher, and Windows 10/11 Immersive/UWP categories) communicating over `127.0.0.1:41919` (`halfcut-ipc`) with a windowless **Windows System Tray (`Shell_NotifyIconW`)** daemon (`halfcutd.exe`: live model/dictionary reload, ZBT delta save, session reset, and clean exit).
   - **Linux & CLI**: `halfcut-linux-bridge` (Fcitx5 / IBus / JSON-line adapter) and `halfcut` CLI (`convert`, `bench`, `verify`, `daemon-status`, `reload-model`, `daemon-stop`).
   - **GPU Training (`galois_03a` in Project Galois)**: Trained on CUDA (`RC-Muon` + WSD + span-masked `<OUT>..=<COMMIT>` cross-entropy on open corpora/dictionaries) and exported to `.hcpt` (`HCPT03A1`, FP32 / BF16 / row-wise INT8).

## Windows 10/11 IME Installation & Seamless Updates

### 1. Build & Install on Windows 10/11

Place trained `.hcpt` checkpoints (e.g. `galois_03a_mini8m_i8.hcpt`) under `models\`, then build and install from PowerShell:

```powershell
# Build release DLL + daemon + CLI and create dist\halfcut-windows-x86_64.zip
powershell -NoProfile -ExecutionPolicy Bypass -File .\packaging\windows\build-package.ps1

# Install into C:\Program Files\halfcut, grant AppContainer ACLs, register TSF & start halfcutd.exe
.\packaging\windows\install.cmd -SelfElevate
```

Once installed, press **`Win + Space`** to switch to **Halfcut Japanese IME** (toggle Japanese/direct input with **半角/全角**, **`Alt + ~`**, or **`Ctrl + Space`**).

### 2. Three Ways to Update Without Rebooting

Because Windows locks active in-process TSF DLLs (`halfcut_win_tsf.dll`) inside open GUI applications, Halfcut uses a **two-tier hot-swapping proxy loader (`C:\Program Files\halfcut\tsf\halfcut_tsf_loader.dll`) + immutable side-by-side TSF slots (`C:\Program Files\halfcut\tsf\<version>-<sha8>\halfcut_win_tsf.dll`)** combined with **live IPC model hot-reload**:

```powershell
# A. Zero-downtime .hcpt model hot-reload (< 50 ms across all open apps, preserves ZBT user vocabulary!)
.\packaging\windows\update.cmd -ModelOnly -ModelPath .\models\galois_03a_mini8m_i8.hcpt

# B. Update TSF DLL + halfcutd.exe + models from a local build or extracted folder (no reboot, safe while apps are open)
.\packaging\windows\update.cmd -FromDir .\dist\halfcut-windows-x86_64 -SelfElevate

# C. Online SHA-256-verified update directly from GitHub Releases
.\packaging\windows\update.cmd -FromGitHub -SelfElevate
```

### 3. Uninstall

```powershell
# Unregister TSF, stop halfcutd.exe, and remove C:\Program Files\halfcut (add -PurgeUserData to also delete user_zbt.hczbt)
.\packaging\windows\uninstall.cmd -SelfElevate
```

## CLI & Daemon Management

```bash
# Convert clauses (auto-discovers models/galois_03a_mini8m_i8.hcpt)
cargo run --release -p halfcut-cli -- convert --top-k 4 konnichiwa nihongo toukyou arigatou nhng rgt

# Run all 5 formal & bit-integrity verification gates (V1..V5) and 4-category CER/latency benchmark
cargo run --release -p halfcut-cli -- verify
cargo run --release -p halfcut-cli -- bench --iters 20

# Live daemon status, atomic .hcpt model hot-reload, and graceful shutdown
cargo run --release -p halfcut-cli -- daemon-status
cargo run --release -p halfcut-cli -- reload-model --model models/galois_03a_mini8m_i8.hcpt
cargo run --release -p halfcut-cli -- daemon-stop
```

## Repository Layout

```text
halfcut/
├── Cargo.toml                  # Zero-dep Rust 2024 workspace
├── README.md
├── SPEC.md                     # Architecture, byte protocol, and .hcpt spec
├── .github/workflows/
│   └── windows-release.yml     # Windows x86_64 CI test, TSF ZIP packaging & GitHub Release publisher
├── packaging/windows/
│   ├── build-package.ps1       # Builds halfcut_win_tsf.dll / halfcutd.exe / halfcut.exe & SHA256 ZIP
│   ├── install.ps1             # HKLM + MSCTF installer with AppContainer ACLs & logon auto-start
│   ├── update.ps1              # Live .hcpt hot-reload (-ModelOnly), local (-FromDir) & GitHub updater
│   └── uninstall.ps1           # Clean TSF unregistration & reboot-deferred locked-DLL cleanup
├── crates/
│   ├── halfcut-dfa/            # 8-state RFC-3629 UTF-8 DFA, SubwordCutter & byte framing
│   ├── halfcut-format/         # .hcpt (HCPT03A1) & .hczbt checkpoint/delta codec
│   ├── halfcut-tensor/         # Scalar + runtime AVX2/FMA SIMD tensor & Spin(4) kernels
│   ├── halfcut-engine/         # Galois-03a O(1)-memory CPU streaming inference & ZBT engine
│   ├── halfcut-ime/            # IME session state machine, candidate beam & live rewind
│   ├── halfcut-ipc/            # Cross-platform low-latency framed binary IPC protocol
│   ├── halfcutd/               # Per-user resident session daemon with live .hcpt hot-reload
│   ├── halfcut-win-tsf/        # Zero-dep Windows 10/11 TSF COM TIP, GDI candidate popup & launcher
│   ├── halfcut-win-tsf-loader/ # Permanent-CLSID hot-swapping Windows TSF proxy loader shim
│   ├── halfcut-linux-bridge/   # Linux Fcitx5 / IBus / line-RPC bridge client
│   └── halfcut-cli/            # `halfcut` CLI (`convert`, `bench`, `verify`, `reload-model`, ...)
└── tools/
    └── halfcut-datagen/        # Standalone offline kanji->romaji & corruption dataset builder
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
