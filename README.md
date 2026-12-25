# Halfcut

**Halfcut** is a tokenizer-free, $O(1)$-memory neural Japanese IME written in **zero-dependency Rust 2024** for **Windows 10/11 (TSF + native WinUI 3)** and **Linux (Fcitx5 / IBus / CLI)**, powered by the **Project Galois `Galois-03a` (`2-Tier Plan-A ByteWing × Looped WordTrunk` + `GOPA` + `ZBT` + `ARL`)** causal sequence architecture.

> **Name**: *Halfcut* — cutting keystrokes roughly in half via consonant-first / vowel-optional typing, and cutting away the legacy IME stack (no BPE tokenizer, no static dictionary trie, zero external runtime crates in the core engine, daemon, and Windows TSF DLL).

## Core Thesis

Conventional Japanese IMEs (and two-stage neural rerankers) rely on a static dictionary + lattice beam search followed by a fixed-window BPE model. Halfcut replaces the entire pipeline with a **single-stage, constant-memory UTF-8 byte-stream neural engine** shared across all applications via a lightweight resident session daemon (`halfcutd`):

1. **Mode-less JP/EN + Flicker-Free Live Kanji Conversion + Vowel-Optional Shorthand Lattice + Forced Kana/English Keys**:
   - **Automatic JP/EN Recognition (`自動日英認識`)**: Type inline English words, multi-word English sentences (`I want to go`, `git commit --amend`), URLs, CLI flags, `camelCase`, and mixed Japanese clauses (`kyouhagoogledekensaku` → `今日はgoogleで検索`, `ashitanomeetingwotsuika` → `明日のmeetingを追加`) without toggling `半角/全角`.
   - **Flicker-Free Live Kanji Conversion (`ライブ変換`)**: Automatically converts Japanese clauses (`>= 2` morae) while typing using an exact-reading Mozc OSS + SCOWL (`HCDICT02`) Viterbi/A* lattice reranked by `Galois-03a` with consonant-tail hold, prefix hysteresis, and `O(1)` per-chunk score caching (`Enter` commits directly; `Esc` steps back to Hiragana; toggleable live from WinUI 3 Settings).
   - **Partial & Full Vowel-Omission Shorthand Lattice**: Expands both partial vowel-dropped sentences (`anmrsgkhni` → `あんまりすごくはない`, `knnchwa` → `こんにちは`, `tkyo` → `東京`) and pure consonant skeletons (`nhng` → `日本語`, `rgt` → `ありがとう`) directly over the sorted Mozc reading buckets (`0 B` extra dictionary size) + `Galois-03a` reranking, with zero raw-ASCII consonant leakage.
   - **SKK / Google Japanese Input `z`-Prefix Arrow & Symbol Shortcuts**: Type `zh` (`←`), `zj` (`↓`), `zk` (`↑`), `zl` (`→`), `z[` (`『`), `z]` (`』`), `z,` (`‥`), `z.` (`…`), `z/` (`・`), `z-` (`〜`) directly (with `⇒`/`【`/`…` variants on `Space`).
   - **Forced Kana / Forced Japanese / Forced English Conversion**: Mid-composition `半角/全角` (`Alt + ~`) flips the active preedit between Japanese (`かな・漢字`) and raw ASCII without cancelling composition; `F6` / `Ctrl + U` (`Ctrl + J`) locks forced Hiragana (`強制かな変換`); `F7` / `Ctrl + I` (`Ctrl + K`) locks full-width Katakana; `F8` / `Ctrl + O` locks half-width Katakana; `F9` / `Ctrl + P` (`Ctrl + L`) cycles full-width ASCII; `F10` / `無変換` / `Ctrl + T` (`Ctrl + ;`) cycles half-width English (`強制英字変換`); and `Shift + F6..F10` / `F11` commits immediately in one stroke.
   - **Double-Tap `Ctrl` Inline Correction & Feedback Card (`Ctrl` 2回押しインライン訂正・即時学習)**: Double-tapping `Ctrl` during active composition opens a native WinUI 3 acrylic input card directly beside the caret where you can edit, paste, or convert (`F6..F10`) the target surface; pressing `Enter` commits the corrected text into the host application while immediately persisting the `(reading → surface)` feedback into both the Mozc lattice user lexicon (`user_lexicon.tsv`) and `Galois-03a` ZBT (`user_zbt.hczbt`), while `Esc` cancels and restores your preedit.
2. **Galois `Galois-03a` $O(1)$ Causal Architecture**:
   - **8-State RFC-3629 `Utf8Dfa` + Self-Synchronizing Subword Cutter**: Tokenizer-free UTF-8 byte-level decoding (`1..=9 B/word`, `0%` phase drift, `0` `U+FFFD` by construction).
   - **`2-Tier Plan-A` (`ByteWing` × `WordTrunk`)**: Causal 4-order byte Engram + tight local SWA + delayed 128-slot `U-MES-KV` exact copy bridge paired with a weight-tied 4-expert shared-bank `MES-MoE` trunk.
   - **`GOPA` + `ARL` + `ZBT` Integration**: Multi-hypothesis `Spin(4)` gauge operators (`GOPA`) for `<ALT>` candidates; adaptive reasoning loops (`ARL`); and zero-backprop 3-clock nullspace plasticity (`ZBT`) that learns proper nouns and code identifiers upon `<COMMIT>` across all apps in the session without grammar drift (`2.35 MiB` constant $O(1)$ session state for `mini-8m`).
3. **Thin OS Frontends + Native WinUI 3 UI Host + Shared Resident Daemon (`halfcutd`)**:
   - **Windows 10/11**:
     - **Permanent-CLSID Hot-Swapping Dual-Arch TSF Loader (`halfcut_tsf_loader.dll`, x64 + x86 WOW64) + Core TSF TIP (`halfcut_win_tsf.dll`)**: Zero-dependency Rust COM DLLs (`0` GDI dependency) with full `ITfCompartment` (`A`/`あ` taskbar sync), `ITfInputScope` (password/private auto-bypass), `ITfDisplayAttributeProvider`, `ITfFnReconversion`, `ITfUIElement` (fullscreen games), vertical writing, and surrounding-text support, communicating over user-isolated AppContainer-capable Windows Named Pipes (`\\.\pipe\halfcutd-<user_hash>`) with 32-byte per-user token authentication.
     - **Native WinUI 3 / Windows App SDK 1.8 Settings (`halfcut_settings.exe`, `MicaBackdrop`) & Resident Input Overlay Host (`halfcut_ui_host.exe`, `DesktopAcrylicBackdrop`, Named Pipe)**: Renders paginated candidate cards (100+ single-kanji candidates, homophone usage annotations, prediction badges, vertical layout), 6-pill forced-mode HUD, `Ctrl`×2 inline correction card, 17-POS user dictionary manager (MS-IME/Mozc import & export), keymap/romaji/JIS-Kana/punctuation/incognito settings, and 1-click self-updater.
   - **Linux & CLI**: `halfcut-linux-ime` (`halfcut-linux-bridge` + `packaging/linux/fcitx5-halfcut` Fcitx5 C++ addon & IBus component) and `halfcut` CLI (`convert`, `reconvert`, `config`, `import-dict`, `export-dict`, `reset-learning`, `bench`, `verify`, `daemon-status`, `reload-model`, `self-update`, `daemon-stop`).

## Windows 10/11 Installation & Zero-UAC Updates

### 1. Install From GitHub Releases (Recommended — Zero SmartScreen Warning)

Run the SHA-256-verified PowerShell one-liner (downloads directly from GitHub Releases without browser Mark-of-the-Web, verifies SHA-256, auto-checks `Windows App Runtime 1.8`, registers Halfcut TSF with a one-time UAC prompt, and enables **Zero-UAC updates** for all future releases):

```powershell
irm https://github.com/mikan-919/halfcut/releases/latest/download/get-halfcut.ps1 | iex
```

Alternatively, download **`halfcut-setup-x86_64.exe`** (single-file GUI setup wizard; supports `/S` for silent installs) from [GitHub Releases](https://github.com/mikan-919/halfcut/releases). Once installed, press **`Win + Space`** to switch to **Halfcut Japanese IME**.

### 2. Zero-UAC Updates (No Reboot, No Closing Open Apps)

After initial installation, **updates do not require UAC elevation or app restarts** thanks to the permanent-CLSID `halfcut_tsf_loader.dll` + immutable side-by-side TSF slots (`C:\Program Files\halfcut\tsf\<version>-<sha8>\halfcut_win_tsf.dll`):

- **GUI 1-Click Update**: Click the Halfcut tray icon → **`モデルとシステム`** → **`更新を確認`** → **`vX.Y.Z に更新`**.
- **CLI Self-Update**:
  ```powershell
  C:\Program` Files\halfcut\bin\halfcut.exe self-update
  ```
- **Live `.hcpt` Model Hot-Reload (`< 50 ms`, preserves ZBT user vocabulary)** or **Local Developer Build Update**:
  ```powershell
  .\packaging\windows\update.cmd -ModelOnly -ModelPath .\models\galois_03a_mini8m_i8.hcpt
  .\packaging\windows\update.cmd -FromDir .\dist\halfcut-windows-x86_64 -SelfElevate
  ```

### 3. Build & Publish Release From Source

Place trained `.hcpt` checkpoints (`galois_03a_mini8m_i8.hcpt`) and `halfcut_mozc.hcdict` under `models\`, then run:

```powershell
# Build Rust release binaries + WinUI 3 apps + dist\halfcut-windows-x86_64.zip + dist\halfcut-setup-x86_64.exe
powershell -NoProfile -ExecutionPolicy Bypass -File .\packaging\windows\build-package.ps1

# Preflight-verify (V1..V5 + model presence + Setup EXE SHA-256 trailer) and publish to GitHub Releases via gh CLI
powershell -NoProfile -ExecutionPolicy Bypass -File .\packaging\windows\publish-release.ps1 -DryRun
```

### 4. Uninstall

Uninstall from **Windows 11 Settings → Apps → Installed apps → Halfcut Japanese IME** (includes an interactive prompt to keep or delete your personal `user_lexicon.tsv` & `user_zbt.hczbt`), or via PowerShell:

```powershell
.\packaging\windows\uninstall.cmd -SelfElevate
```

## CLI & Daemon Management

```bash
# Convert clauses (auto-discovers models/galois_03a_mini8m_i8.hcpt)
cargo run --release -p halfcut-cli -- convert --top-k 4 konnichiwa nihongo toukyou arigatou nhng rgt

# Run all 5 formal & bit-integrity verification gates (V1..V5) and 4-category CER/latency benchmark
cargo run --release -p halfcut-cli -- verify
cargo run --release -p halfcut-cli -- bench --iters 20

# Live daemon status, atomic .hcpt model hot-reload, GitHub self-update check, and graceful shutdown
cargo run --release -p halfcut-cli -- daemon-status
cargo run --release -p halfcut-cli -- reload-model --model models/galois_03a_mini8m_i8.hcpt
cargo run --release -p halfcut-cli -- self-update --check
cargo run --release -p halfcut-cli -- daemon-stop
```

## Repository Layout

```text
halfcut/
├── Cargo.toml                  # Zero-dep Rust 2024 workspace (v0.1.20)
├── README.md
├── SPEC.md                     # Architecture, byte protocol, and .hcpt spec
├── .github/workflows/
│   └── windows-release.yml     # Windows x86_64 CI test, WinUI 3 + Setup EXE builder & Release publisher
├── packaging/windows/
│   ├── build-package.ps1       # Builds Rust + WinUI 3 apps + halfcut-setup-x86_64.exe + SHA256SUMS.txt
│   ├── build-setup-exe.ps1     # Compiles single-file self-extracting C++20/BCrypt TaskDialog installer
│   ├── publish-release.ps1     # Preflight-verified one-command GitHub Release publisher (gh CLI)
│   ├── get-halfcut.ps1         # Zero-SmartScreen SHA-256-verified PowerShell 1-liner bootstrapper
│   ├── install.ps1             # 1-time UAC -> Zero-UAC forever installer, WinAppRuntime 1.8 check & Shortcuts
│   ├── update.ps1              # Zero-UAC GitHub/local updater & live .hcpt hot-reload (-ModelOnly)
│   ├── uninstall.ps1           # Installed Apps uninstaller with user-dictionary retention prompt
│   ├── setup-stub/             # Native Win32 TaskDialogIndirect + CNG SHA-256 single-file setup stub
│   ├── winui3-settings/        # Native C++/WinRT WinUI 3 Settings & 1-click Updater app (MicaBackdrop)
│   └── winui3-ui-host/         # Resident pre-warmed WinUI 3 candidate, mode-pill & Ctrl×2 overlay host
├── crates/
│   ├── halfcut-dfa/            # 8-state RFC-3629 UTF-8 DFA, SubwordCutter & byte framing
│   ├── halfcut-format/         # .hcpt (HCPT03A1) & .hczbt checkpoint/delta codec
│   ├── halfcut-tensor/         # Scalar + runtime AVX2/FMA SIMD tensor & Spin(4) kernels
│   ├── halfcut-engine/         # Galois-03a O(1)-memory CPU streaming inference & ZBT engine
│   ├── halfcut-ime/            # IME session state machine, candidate beam & live rewind
│   ├── halfcut-ipc/            # Cross-platform low-latency framed binary IPC protocol
│   ├── halfcutd/               # Per-user resident session daemon with live .hcpt hot-reload
│   ├── halfcut-win-tsf/        # Zero-dep Windows 10/11 TSF COM TIP & non-blocking WinUI 3 bridge
│   ├── halfcut-win-tsf-loader/ # Permanent-CLSID hot-swapping Windows TSF proxy loader shim
│   ├── halfcut-linux-bridge/   # Linux Fcitx5 / IBus / line-RPC bridge client
│   └── halfcut-cli/            # `halfcut` CLI (`convert`, `bench`, `verify`, `self-update`, ...)
└── tools/
    └── halfcut-datagen/        # Standalone offline kanji->romaji & corruption dataset builder
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
