#![forbid(unsafe_code)]

//! Mode-less automatic Japanese/English recognition (`自動日英認識`), mixed JP+EN Viterbi
//! segmentation, mora counting & pending-consonant stabilization for flicker-free Live Kanji
//! Conversion (`ライブ変換`), and `F6`..`F10` transliteration helpers.

use std::sync::OnceLock;

use crate::lattice::MozcLatticeDict;
use crate::romaji_fallback;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LearnedLangPref {
    English,
    Japanese,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JpEnSpan {
    Japanese {
        raw: String,
        yomi_live: String,
        yomi_convert: String,
        stable_yomi: String,
        pending_tail: String,
    },
    English {
        raw: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentedInput {
    pub spans: Vec<JpEnSpan>,
    /// Full mixed Hiragana + preserved English + trailing pending Romaji consonants (`"きょうはgoogleでけんさk"`).
    pub mixed_yomi_live: String,
    /// Full mixed Hiragana (with trailing lone `'n'` resolved to `'ん'`) + preserved English (`"きょうはgoogleでけんさく"`).
    pub mixed_yomi_convert: String,
    /// Completed mixed reading prefix excluding any trailing unfinished Romaji consonant (`"きょうはgoogleでけんさ"`).
    pub stable_convert_prefix: String,
    /// Trailing unfinished Romaji consonant(s) at the end of a Japanese span (`"k"`, `"sh"`, `"n"`, etc.).
    pub pending_romaji_tail: String,
    /// `true` when the active trailing span is English / opaque ASCII (so `Space` appends `' '`).
    pub ends_with_english: bool,
    /// `true` when every non-empty span is English / opaque ASCII (`"I want to go"`, `"git commit"`).
    pub is_all_english: bool,
    /// `true` when any Japanese span contains vowel-omitted / consonant-subsequence shorthand
    /// (`"anmrsgkhni"`, `"anmr"`, `"nhng"`, `"rgt"`, `"knnchwa"`, `"tkyo"`).
    pub has_shorthand: bool,
    /// Number of substantive Japanese kana morae across Japanese spans (threshold `>= 2` for live Kanji).
    pub japanese_mora_count: usize,
}

const RAW_CORE_EN_WORDS: &[&str] = &[
    // Everyday core English (tiered high-frequency words)
    "about",
    "above",
    "access",
    "account",
    "across",
    "action",
    "active",
    "actual",
    "actually",
    "add",
    "added",
    "adding",
    "address",
    "admin",
    "after",
    "again",
    "against",
    "agent",
    "agents",
    "always",
    "amazon",
    "among",
    "amount",
    "android",
    "another",
    "answer",
    "anthropic",
    "anyone",
    "anything",
    "apple",
    "apply",
    "april",
    "arch",
    "around",
    "array",
    "article",
    "ascii",
    "async",
    "atomic",
    "attach",
    "audio",
    "august",
    "author",
    "auto",
    "available",
    "average",
    "await",
    "away",
    "awesome",
    "awk",
    "azure",
    "azookey",
    "back",
    "background",
    "backup",
    "basic",
    "batch",
    "beam",
    "because",
    "become",
    "before",
    "begin",
    "behind",
    "being",
    "below",
    "bench",
    "benchmark",
    "best",
    "better",
    "between",
    "binary",
    "black",
    "block",
    "blog",
    "blue",
    "bluetooth",
    "board",
    "body",
    "book",
    "bool",
    "boolean",
    "boot",
    "border",
    "both",
    "bottom",
    "bound",
    "box",
    "branch",
    "brand",
    "break",
    "bridge",
    "brief",
    "bring",
    "browser",
    "btop",
    "buffer",
    "bug",
    "bugs",
    "build",
    "builder",
    "building",
    "built",
    "bun",
    "bundle",
    "button",
    "byte",
    "bytes",
    "cache",
    "call",
    "called",
    "camel",
    "camera",
    "cancel",
    "candidate",
    "canvas",
    "card",
    "care",
    "cargo",
    "case",
    "cases",
    "cat",
    "catch",
    "cause",
    "center",
    "change",
    "changed",
    "channel",
    "char",
    "chars",
    "chart",
    "chat",
    "chatgpt",
    "check",
    "checked",
    "child",
    "chmod",
    "choice",
    "choose",
    "chown",
    "chrome",
    "chunk",
    "chunks",
    "class",
    "claude",
    "clean",
    "clear",
    "click",
    "client",
    "clip",
    "clipboard",
    "clock",
    "clone",
    "close",
    "closed",
    "cloud",
    "cloudflare",
    "cls",
    "club",
    "cluster",
    "cmake",
    "code",
    "codec",
    "coding",
    "cold",
    "collect",
    "color",
    "column",
    "command",
    "commands",
    "comment",
    "commit",
    "commits",
    "common",
    "company",
    "compare",
    "compile",
    "compiler",
    "complete",
    "compose",
    "compute",
    "config",
    "confirm",
    "connect",
    "console",
    "const",
    "context",
    "control",
    "convert",
    "copy",
    "core",
    "correct",
    "cost",
    "costs",
    "could",
    "count",
    "country",
    "course",
    "cover",
    "cpu",
    "crash",
    "crate",
    "crates",
    "create",
    "created",
    "cross",
    "css",
    "ctrl",
    "cuda",
    "curl",
    "current",
    "cursor",
    "custom",
    "cycle",
    "daemon",
    "daily",
    "dark",
    "data",
    "database",
    "date",
    "days",
    "deadlock",
    "debug",
    "debian",
    "december",
    "decode",
    "decoder",
    "default",
    "define",
    "delay",
    "delete",
    "delta",
    "demo",
    "deno",
    "depend",
    "deploy",
    "depth",
    "design",
    "desktop",
    "detail",
    "detect",
    "dev",
    "device",
    "dialog",
    "dict",
    "dictionary",
    "diff",
    "different",
    "digit",
    "dir",
    "direct",
    "directory",
    "disable",
    "discord",
    "disk",
    "display",
    "dist",
    "docker",
    "docs",
    "document",
    "does",
    "doing",
    "domain",
    "done",
    "double",
    "down",
    "download",
    "draft",
    "drive",
    "driver",
    "drop",
    "during",
    "each",
    "early",
    "easy",
    "echo",
    "edge",
    "edit",
    "editor",
    "effect",
    "either",
    "element",
    "else",
    "emacs",
    "email",
    "embed",
    "emoji",
    "empty",
    "enable",
    "encode",
    "encoder",
    "end",
    "engine",
    "english",
    "enjoy",
    "enough",
    "enter",
    "entry",
    "enum",
    "env",
    "episodic",
    "equal",
    "error",
    "errors",
    "escape",
    "eval",
    "even",
    "event",
    "events",
    "ever",
    "every",
    "everybody",
    "everyone",
    "everything",
    "exact",
    "example",
    "except",
    "exec",
    "execute",
    "exist",
    "exit",
    "expand",
    "expect",
    "export",
    "extend",
    "external",
    "extra",
    "extract",
    "face",
    "fact",
    "fail",
    "failed",
    "fallback",
    "false",
    "family",
    "fast",
    "faster",
    "fcitx",
    "feature",
    "features",
    "february",
    "fedora",
    "feed",
    "feel",
    "fetch",
    "field",
    "fields",
    "figma",
    "file",
    "files",
    "fill",
    "filter",
    "final",
    "find",
    "fine",
    "finish",
    "firefox",
    "first",
    "fix",
    "fixed",
    "flag",
    "flags",
    "flake",
    "flash",
    "flat",
    "float",
    "floor",
    "flow",
    "flush",
    "focus",
    "folder",
    "follow",
    "font",
    "fonts",
    "force",
    "form",
    "format",
    "found",
    "frame",
    "free",
    "freeze",
    "fresh",
    "friday",
    "friend",
    "from",
    "front",
    "frontend",
    "full",
    "function",
    "future",
    "galois",
    "game",
    "games",
    "gate",
    "gates",
    "gemini",
    "general",
    "generate",
    "get",
    "gets",
    "gguf",
    "ghq",
    "gif",
    "git",
    "github",
    "gitlab",
    "give",
    "given",
    "global",
    "glyph",
    "gnome",
    "goal",
    "going",
    "good",
    "google",
    "gpu",
    "grad",
    "grammar",
    "grant",
    "graph",
    "great",
    "green",
    "grep",
    "grid",
    "group",
    "guard",
    "guess",
    "guide",
    "gui",
    "habit",
    "half",
    "halfcut",
    "handle",
    "handler",
    "happy",
    "hard",
    "hash",
    "have",
    "having",
    "head",
    "header",
    "health",
    "heap",
    "heavy",
    "height",
    "hello",
    "help",
    "helper",
    "here",
    "hidden",
    "hide",
    "high",
    "history",
    "hold",
    "home",
    "hook",
    "host",
    "hot",
    "hotel",
    "hour",
    "hours",
    "house",
    "however",
    "html",
    "htop",
    "http",
    "https",
    "human",
    "hybrid",
    "ibus",
    "icon",
    "icons",
    "idea",
    "idle",
    "ignore",
    "image",
    "images",
    "ime",
    "imes",
    "impl",
    "import",
    "include",
    "index",
    "info",
    "init",
    "inline",
    "input",
    "insert",
    "inside",
    "install",
    "instance",
    "instead",
    "int",
    "integer",
    "intel",
    "intent",
    "internal",
    "into",
    "invalid",
    "ios",
    "ipad",
    "iphone",
    "issue",
    "issues",
    "item",
    "items",
    "iter",
    "january",
    "japan",
    "japanese",
    "java",
    "javascript",
    "jetbrains",
    "job",
    "jobs",
    "join",
    "jpg",
    "json",
    "july",
    "jump",
    "june",
    "just",
    "kanji",
    "katakana",
    "keep",
    "kernel",
    "kernels",
    "key",
    "keyboard",
    "keymap",
    "keys",
    "kill",
    "kind",
    "know",
    "known",
    "kotlin",
    "kubectl",
    "kubernetes",
    "label",
    "lang",
    "language",
    "large",
    "last",
    "late",
    "later",
    "latest",
    "latin",
    "lattice",
    "launch",
    "launcher",
    "layer",
    "layout",
    "lazy",
    "lead",
    "learn",
    "learned",
    "learning",
    "lease",
    "least",
    "leave",
    "left",
    "length",
    "less",
    "let",
    "letter",
    "level",
    "lexicon",
    "lib",
    "library",
    "license",
    "life",
    "light",
    "like",
    "limit",
    "line",
    "lines",
    "link",
    "linker",
    "links",
    "linux",
    "list",
    "listen",
    "live",
    "llama",
    "load",
    "loaded",
    "local",
    "localscale",
    "lock",
    "log",
    "login",
    "logout",
    "logs",
    "long",
    "look",
    "loop",
    "loss",
    "love",
    "low",
    "lower",
    "mac",
    "machine",
    "macos",
    "macro",
    "magic",
    "mail",
    "main",
    "major",
    "make",
    "man",
    "manager",
    "manifest",
    "manual",
    "many",
    "map",
    "march",
    "margin",
    "mark",
    "markdown",
    "mask",
    "master",
    "match",
    "math",
    "matrix",
    "max",
    "may",
    "maybe",
    "mean",
    "media",
    "meet",
    "meeting",
    "meltype",
    "member",
    "memo",
    "memory",
    "menu",
    "merge",
    "message",
    "meta",
    "method",
    "metric",
    "micro",
    "microsoft",
    "middle",
    "might",
    "min",
    "mind",
    "mini",
    "minute",
    "miss",
    "mixed",
    "mkdir",
    "mobile",
    "mock",
    "mod",
    "mode",
    "model",
    "models",
    "modern",
    "modify",
    "module",
    "moment",
    "monday",
    "money",
    "monitor",
    "month",
    "more",
    "morning",
    "most",
    "mount",
    "mouse",
    "move",
    "movie",
    "mozc",
    "mozkey",
    "mp4",
    "much",
    "multi",
    "music",
    "must",
    "mutex",
    "name",
    "named",
    "names",
    "native",
    "natural",
    "near",
    "need",
    "needs",
    "neovim",
    "net",
    "network",
    "neural",
    "never",
    "new",
    "news",
    "next",
    "nextjs",
    "nice",
    "night",
    "nix",
    "nixos",
    "node",
    "nodejs",
    "nodes",
    "noise",
    "none",
    "normal",
    "note",
    "notes",
    "nothing",
    "notice",
    "notify",
    "notion",
    "november",
    "now",
    "npm",
    "null",
    "number",
    "nvidia",
    "nvim",
    "nvme",
    "object",
    "obsidian",
    "october",
    "off",
    "office",
    "offline",
    "often",
    "okay",
    "old",
    "ollama",
    "once",
    "one",
    "online",
    "only",
    "onnx",
    "open",
    "openai",
    "operate",
    "option",
    "options",
    "order",
    "origin",
    "other",
    "others",
    "ouch",
    "out",
    "outline",
    "output",
    "over",
    "owner",
    "pack",
    "package",
    "page",
    "pages",
    "paint",
    "pair",
    "panel",
    "panic",
    "paper",
    "param",
    "parent",
    "park",
    "parse",
    "parser",
    "part",
    "party",
    "pass",
    "passed",
    "paste",
    "patch",
    "path",
    "paths",
    "pattern",
    "pause",
    "pdf",
    "pending",
    "people",
    "perf",
    "period",
    "person",
    "phase",
    "phone",
    "photo",
    "pick",
    "piece",
    "ping",
    "pip",
    "pipe",
    "pixel",
    "place",
    "plan",
    "platform",
    "play",
    "player",
    "please",
    "plugin",
    "plus",
    "png",
    "pnpm",
    "point",
    "policy",
    "poll",
    "pong",
    "pool",
    "pop",
    "popd",
    "popup",
    "port",
    "post",
    "power",
    "powershell",
    "preedit",
    "prefer",
    "prefix",
    "preset",
    "press",
    "prev",
    "preview",
    "price",
    "primary",
    "print",
    "privacy",
    "private",
    "probe",
    "problem",
    "proc",
    "process",
    "prod",
    "product",
    "profile",
    "program",
    "project",
    "prompt",
    "proper",
    "protect",
    "proto",
    "protocol",
    "prove",
    "proxy",
    "pub",
    "public",
    "pull",
    "push",
    "pushd",
    "put",
    "pwd",
    "pytest",
    "python",
    "pytorch",
    "qiita",
    "quant",
    "query",
    "queue",
    "quick",
    "quiet",
    "quit",
    "quote",
    "radio",
    "ram",
    "random",
    "range",
    "rank",
    "rate",
    "ratio",
    "raw",
    "react",
    "read",
    "reader",
    "reading",
    "readme",
    "ready",
    "real",
    "really",
    "reason",
    "rebase",
    "receive",
    "recent",
    "record",
    "recover",
    "rect",
    "red",
    "reduce",
    "ref",
    "refresh",
    "reg",
    "regex",
    "region",
    "register",
    "registry",
    "reject",
    "release",
    "reload",
    "remain",
    "remote",
    "remove",
    "render",
    "repair",
    "repeat",
    "replace",
    "reply",
    "repo",
    "report",
    "request",
    "require",
    "rescue",
    "reset",
    "resize",
    "resolve",
    "resource",
    "response",
    "rest",
    "restart",
    "restore",
    "result",
    "resume",
    "retain",
    "retry",
    "return",
    "review",
    "rewind",
    "right",
    "ripgrep",
    "rmdir",
    "road",
    "role",
    "romaji",
    "root",
    "rope",
    "round",
    "route",
    "router",
    "row",
    "rows",
    "rpm",
    "rsync",
    "rule",
    "rules",
    "run",
    "running",
    "runtime",
    "rust",
    "rustc",
    "rustup",
    "safari",
    "safe",
    "safety",
    "same",
    "sample",
    "saturday",
    "save",
    "saved",
    "scale",
    "scan",
    "scene",
    "schema",
    "schorl",
    "scowl",
    "school",
    "scoop",
    "scope",
    "score",
    "scp",
    "screen",
    "script",
    "scroll",
    "sdk",
    "search",
    "second",
    "secret",
    "section",
    "secure",
    "sed",
    "see",
    "seed",
    "seek",
    "segment",
    "select",
    "self",
    "send",
    "sense",
    "sentence",
    "september",
    "serde",
    "serial",
    "serve",
    "server",
    "service",
    "session",
    "set",
    "setsuna",
    "setting",
    "settings",
    "setup",
    "seven",
    "shall",
    "shape",
    "share",
    "shared",
    "shell",
    "shift",
    "shop",
    "short",
    "should",
    "show",
    "shown",
    "shutdown",
    "side",
    "sign",
    "signal",
    "simd",
    "simple",
    "since",
    "single",
    "sink",
    "site",
    "six",
    "size",
    "skill",
    "skills",
    "skip",
    "slack",
    "sleep",
    "slice",
    "slide",
    "slot",
    "slow",
    "small",
    "smart",
    "smooth",
    "snap",
    "snapshot",
    "socket",
    "soft",
    "software",
    "solid",
    "solve",
    "some",
    "someone",
    "something",
    "sometimes",
    "song",
    "soon",
    "sort",
    "sound",
    "source",
    "space",
    "span",
    "spawn",
    "spec",
    "special",
    "speech",
    "speed",
    "spell",
    "split",
    "sprint",
    "sql",
    "square",
    "ssd",
    "ssh",
    "ssl",
    "stable",
    "stack",
    "stage",
    "standard",
    "start",
    "started",
    "stash",
    "state",
    "static",
    "stats",
    "status",
    "stay",
    "step",
    "steps",
    "still",
    "stop",
    "storage",
    "store",
    "story",
    "stream",
    "street",
    "strict",
    "stride",
    "string",
    "strip",
    "strong",
    "struct",
    "study",
    "style",
    "sub",
    "submit",
    "sudo",
    "sum",
    "summary",
    "sunday",
    "super",
    "support",
    "sure",
    "surface",
    "svelte",
    "svg",
    "swap",
    "sweet",
    "swift",
    "switch",
    "symbol",
    "sync",
    "syntax",
    "system",
    "tab",
    "table",
    "tag",
    "tags",
    "tail",
    "tailwind",
    "take",
    "taken",
    "talk",
    "tar",
    "target",
    "task",
    "taskbar",
    "tasks",
    "tcp",
    "team",
    "teams",
    "tech",
    "tell",
    "temp",
    "template",
    "ten",
    "tensor",
    "term",
    "terminal",
    "terms",
    "test",
    "tests",
    "text",
    "than",
    "thank",
    "thanks",
    "that",
    "the",
    "their",
    "them",
    "theme",
    "then",
    "there",
    "therefore",
    "these",
    "they",
    "thing",
    "things",
    "think",
    "third",
    "this",
    "those",
    "though",
    "thread",
    "three",
    "through",
    "thursday",
    "ticket",
    "tier",
    "time",
    "timeout",
    "timer",
    "times",
    "tip",
    "title",
    "tls",
    "tmux",
    "today",
    "todo",
    "toggle",
    "together",
    "tokio",
    "token",
    "tokens",
    "toml",
    "tomorrow",
    "tone",
    "tool",
    "tools",
    "tooltip",
    "top",
    "topic",
    "total",
    "touch",
    "town",
    "trace",
    "track",
    "trade",
    "train",
    "training",
    "trait",
    "transfer",
    "tray",
    "tree",
    "trigger",
    "trim",
    "true",
    "trunk",
    "trust",
    "truth",
    "try",
    "tsf",
    "tsv",
    "tuesday",
    "tune",
    "turn",
    "twitter",
    "two",
    "type",
    "types",
    "typescript",
    "ubuntu",
    "udp",
    "under",
    "undo",
    "unicode",
    "unified",
    "union",
    "unique",
    "unit",
    "unix",
    "unknown",
    "unless",
    "unlock",
    "until",
    "unzip",
    "update",
    "updated",
    "upgrade",
    "upload",
    "upon",
    "upper",
    "uri",
    "url",
    "urls",
    "usage",
    "usb",
    "use",
    "used",
    "user",
    "users",
    "using",
    "usually",
    "utf",
    "valid",
    "value",
    "values",
    "var",
    "vec",
    "vector",
    "verify",
    "version",
    "very",
    "via",
    "video",
    "view",
    "vim",
    "virtual",
    "visible",
    "visit",
    "visual",
    "vite",
    "viterbi",
    "vocab",
    "voice",
    "void",
    "volume",
    "vram",
    "vscode",
    "vue",
    "wait",
    "wake",
    "walk",
    "wall",
    "want",
    "wanted",
    "wants",
    "warm",
    "warn",
    "warning",
    "watch",
    "water",
    "wav",
    "way",
    "wayland",
    "web",
    "webpack",
    "website",
    "wednesday",
    "week",
    "weight",
    "weights",
    "welcome",
    "well",
    "went",
    "were",
    "west",
    "wget",
    "what",
    "when",
    "where",
    "whether",
    "which",
    "while",
    "white",
    "who",
    "whole",
    "whom",
    "whose",
    "why",
    "wide",
    "widget",
    "width",
    "wifi",
    "will",
    "win",
    "window",
    "windows",
    "winget",
    "wire",
    "with",
    "within",
    "without",
    "word",
    "words",
    "work",
    "worker",
    "working",
    "works",
    "workspace",
    "world",
    "would",
    "wrap",
    "wrapper",
    "write",
    "writer",
    "writing",
    "wrong",
    "wsl",
    "xargs",
    "xml",
    "yaml",
    "yarn",
    "year",
    "years",
    "yellow",
    "yes",
    "yesterday",
    "yet",
    "yield",
    "you",
    "young",
    "your",
    "youtube",
    "zbt",
    "zenn",
    "zenzai",
    "zero",
    "zip",
    "zone",
    "zoom",
];

/// Short 1–2 letter everyday English/code words valid INSIDE spaced English sentences (`"I want to go in"`, `"sh run.sh"`).
const SHORT_SENTENCE_EN_WORDS: &[&str] = &[
    "a", "am", "an", "as", "at", "be", "by", "do", "fn", "go", "he", "hi", "i", "if", "in", "is",
    "it", "me", "my", "no", "of", "ok", "on", "or", "py", "re", "sh", "so", "to", "ui", "uk", "up",
    "us", "vs", "we",
];

/// Phonotactically non-Japanese 2-letter shell/code commands (`cd`, `ls`, `cp`, `mv`, `rm`, `rg`, `fn`, etc.)
/// recognized as English at token head so `cd ..`, `ls -la`, `fn main()` work seamlessly without
/// hijacking Japanese Romaji onsets (`sh`, `ts`, `py`) or consonant shorthands (`rgt` -> `ありがとう`).
const STANDALONE_CLI_2CHAR_COMMANDS: &[&str] = &[
    "cd", "cp", "df", "fd", "fn", "gh", "gz", "jq", "js", "ln", "ls", "mv", "ps", "rg", "rm", "rs",
    "uv", "wc", "xz",
];

/// Standard Unix/filesystem root directory names that trigger ASCII path mode before `'/'`.
const PATH_ROOT_DIR_WORDS: &[&str] = &[
    "bin", "dev", "etc", "home", "mnt", "opt", "tmp", "usr", "var",
];

/// Romaji-valid 4+-char tech words allowed inline before a Japanese particle / `する` at clause start.
const TECH_PARTICLE_EN_WORDS: &[&str] = &[
    "crate", "demo", "frame", "macro", "main", "mode", "model", "node", "open", "queue", "route",
    "scale", "scene", "score", "share", "slice", "space", "state", "store", "theme", "token",
    "trace", "trait",
];

fn sorted_core_en_words() -> &'static Vec<&'static str> {
    static SORTED: OnceLock<Vec<&'static str>> = OnceLock::new();
    SORTED.get_or_init(|| {
        let mut v = RAW_CORE_EN_WORDS.to_vec();
        v.sort_unstable();
        v.dedup();
        v
    })
}

#[inline]
fn lookup_core_english(lower: &str) -> bool {
    sorted_core_en_words().binary_search(&lower).is_ok()
}

#[inline]
fn has_core_english_prefix(lower_prefix: &str) -> bool {
    if lower_prefix.is_empty() {
        return false;
    }
    let list = sorted_core_en_words();
    let idx = list.partition_point(|&w| w < lower_prefix);
    list.get(idx).is_some_and(|w| w.starts_with(lower_prefix))
}

#[inline]
fn is_short_sentence_en_word(lower: &str) -> bool {
    SHORT_SENTENCE_EN_WORDS.binary_search(&lower).is_ok()
}

#[inline]
fn is_standalone_cli_2char_cmd(lower: &str) -> bool {
    STANDALONE_CLI_2CHAR_COMMANDS.binary_search(&lower).is_ok()
}

#[inline]
fn is_path_root_dir_word(lower: &str) -> bool {
    PATH_ROOT_DIR_WORDS.binary_search(&lower).is_ok()
}

#[inline]
fn is_non_jp_ascii_symbol(b: u8) -> bool {
    matches!(
        b,
        b'_' | b':'
            | b';'
            | b'"'
            | b'`'
            | b'@'
            | b'#'
            | b'$'
            | b'%'
            | b'^'
            | b'&'
            | b'*'
            | b'('
            | b')'
            | b'+'
            | b'='
            | b'{'
            | b'}'
            | b'|'
            | b'<'
            | b'>'
    )
}

#[inline]
fn is_tech_particle_en_word(lower: &str) -> bool {
    TECH_PARTICLE_EN_WORDS.binary_search(&lower).is_ok()
}

/// Counts substantive Japanese morae (`拍`) in a Hiragana/mixed string.
/// Small combination kana (`ゃ`, `ゅ`, `ょ`, `ぁ`..`ぉ`, `ゎ`) merge into the preceding mora;
/// trailing elongation/punctuation on 1-mora interjections (`えー`, `ん？`, `な～`) do not
/// inflate the count past 1 so single-kana interjections never flash bogus Kanji.
pub fn count_japanese_morae(yomi: &str) -> usize {
    let mut base_kana = 0usize;
    let mut extra_marks = 0usize;
    for ch in yomi.chars() {
        if matches!(
            ch,
            'ゃ' | 'ゅ' | 'ょ' | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'ゎ'
        ) {
            continue;
        }
        let cp = ch as u32;
        if (0x3041..=0x3096).contains(&cp) {
            base_kana += 1;
        } else if ch == 'ー' && base_kana >= 2 {
            extra_marks += 1;
        }
    }
    base_kana + extra_marks
}

/// Strict native Japanese Romaji validator:
/// Returns `Some(hiragana)` ONLY if `raw_lower` parses cleanly into Japanese Hiragana
/// with zero leftover ASCII consonants. Allows standard `z`-prefix shortcuts, `x`/`l`-row
/// small kana (`la..lo`, `ltu`, `ltsu`, `lya..lyo`, `lwa`, `lka`, `lke`), `v`-row (`va..vo`,
/// `vya..vyo`), and valid extended foreign-kana spellings (`th`/`dh`/`wh`+vowel, `qw`+vowel,
/// `tw`/`dw`+vowel) while rejecting non-Japanese spellings (`ca/ci/cu/ce/co`, bare `l`/`q`/`v`,
/// `th`/`dh`/`wh` before consonants).
pub fn strict_native_romaji_to_hiragana(raw_lower: &str) -> Option<String> {
    if raw_lower.is_empty() || !raw_lower.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let bytes = raw_lower.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        // Allow SKK / Mozc `z`-prefix arrow & symbol shortcuts (`zh`/`zj`/`zk`/`zl`, etc.) as valid Japanese!
        if b == b'z'
            && let Some(&next_b) = bytes.get(idx + 1)
            && romaji_fallback::match_z_symbol('z', next_b as char).is_some()
        {
            idx += 2;
            continue;
        }
        // Allow explicit Japanese `x`/`l`-prefix small kana rules (`xn` for `x`, `la..lo`/`xa..xo`,
        // `ltu`/`xtu`, `ltsu`/`xtsu`, `lya..lyo`/`xya..xyo`, `lwa`/`xwa`, `lka`/`xka`, `lke`/`xke`).
        if b == b'x' || b == b'l' {
            let b1 = bytes.get(idx + 1).copied().unwrap_or(0);
            let b2 = bytes.get(idx + 2).copied().unwrap_or(0);
            let b3 = bytes.get(idx + 3).copied().unwrap_or(0);
            if (b == b'x' && b1 == b'n') || matches!(b1, b'a' | b'i' | b'u' | b'e' | b'o') {
                idx += 2;
                continue;
            }
            if (b1 == b't' && b2 == b'u')
                || (b1 == b'y' && matches!(b2, b'a' | b'u' | b'o'))
                || (b1 == b'w' && b2 == b'a')
                || (b1 == b'k' && matches!(b2, b'a' | b'e'))
            {
                idx += 3;
                continue;
            }
            if b1 == b't' && b2 == b's' && b3 == b'u' {
                idx += 4;
                continue;
            }
            return None;
        }
        // Allow `v`-row (`va..vo`, `vya/vyi/vyu/vye/vyo`).
        if b == b'v' {
            let b1 = bytes.get(idx + 1).copied().unwrap_or(0);
            let b2 = bytes.get(idx + 2).copied().unwrap_or(0);
            if matches!(b1, b'a' | b'i' | b'u' | b'e' | b'o') {
                idx += 2;
                continue;
            }
            if b1 == b'y' && matches!(b2, b'a' | b'i' | b'u' | b'e' | b'o') {
                idx += 3;
                continue;
            }
            return None;
        }
        // Allow `qw`+vowel and `qy`+`a/u/o` (`qwa..qwo`, `qya..qyo`).
        if b == b'q' {
            let b1 = bytes.get(idx + 1).copied().unwrap_or(0);
            let b2 = bytes.get(idx + 2).copied().unwrap_or(0);
            if (b1 == b'w' && matches!(b2, b'a' | b'i' | b'u' | b'e' | b'o'))
                || (b1 == b'y' && matches!(b2, b'a' | b'u' | b'o'))
            {
                idx += 3;
                continue;
            }
            return None;
        }
        if b == b'c' {
            // Only `ch` (+ vowel) is native Japanese Hepburn (`cha/chi/chu/che/cho`).
            if bytes.get(idx + 1) != Some(&b'h') {
                return None;
            }
        }
        // Allow `th`/`dh`/`wh` only when followed by a vowel (`tha..tho`, `dha..dho`, `wha..who`).
        if (b == b't' || b == b'd' || b == b'w') && bytes.get(idx + 1) == Some(&b'h') {
            let b2 = bytes.get(idx + 2).copied().unwrap_or(0);
            if matches!(b2, b'a' | b'i' | b'u' | b'e' | b'o') {
                idx += 3;
                continue;
            }
            return None;
        }
        idx += 1;
    }

    let converted = romaji_fallback::romaji_to_hiragana_for_convert(raw_lower);
    if converted.chars().any(|c| c.is_ascii_alphabetic()) {
        None
    } else {
        Some(converted)
    }
}

/// Returns `true` when `lower` contains extended/foreign romaji spellings (`l`, `q`, `v`, `th`, `dh`, `wh`)
/// that are valid in Japanese loanword/small-kana typing but also occur in common English words
/// such as `love`, `the`, `video`, `when`, and `who`.
#[inline]
fn has_extended_romaji_spelling(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    bytes.iter().enumerate().any(|(idx, &b)| {
        matches!(b, b'l' | b'q' | b'v')
            || (matches!(b, b't' | b'd' | b'w') && bytes.get(idx + 1) == Some(&b'h'))
    })
}

/// Splits a Japanese Romaji chunk into `(completed_romaji_prefix, pending_trailing_consonants)`.
///
/// For example:
/// - `"kyouha"` -> `("kyouha", "")`
/// - `"kyouhk"` -> `("kyouh", "k")` -> wait: `"kyouha"` + `"k"` = `"kyouhak"` -> `("kyouha", "k")`
/// - `"tenk"` -> `("ten", "k")` (where `"ten"` before `'k'` has resolved `'n'` -> `"てん"`!)
/// - `"imasen"` -> `("imase", "n")` during live typing so `'n'` + `'a'` can still form `"な"`!
pub fn split_japanese_pending_tail(raw_jp: &str) -> (&str, &str, String) {
    if raw_jp.is_empty() {
        return ("", "", String::new());
    }
    // Do not split pure consonant shorthand skeletons (`nhng`, `rgt`).
    if romaji_fallback::is_pure_consonant_skeleton(raw_jp) {
        let hira = romaji_fallback::romaji_to_hiragana_best_effort(raw_jp);
        return (raw_jp, "", hira);
    }

    let live_hira = romaji_fallback::romaji_to_hiragana_best_effort(raw_jp);
    // Count trailing ASCII lowercase consonant letters still sitting at the end of `live_hira`
    let mut tail_ascii_bytes = 0usize;
    for ch in live_hira.chars().rev() {
        if ch.is_ascii_lowercase() && !matches!(ch, 'a' | 'i' | 'u' | 'e' | 'o') {
            tail_ascii_bytes += 1;
        } else {
            break;
        }
    }

    if tail_ascii_bytes == 0 || tail_ascii_bytes > raw_jp.len() {
        return (raw_jp, "", live_hira);
    }

    let split_raw = raw_jp.len() - tail_ascii_bytes;
    let stable_hira = live_hira[..live_hira.len() - tail_ascii_bytes].to_string();
    (&raw_jp[..split_raw], &raw_jp[split_raw..], stable_hira)
}

/// Returns `true` when `tail` can be the unfinished leading consonant(s) of a SINGLE standard
/// Hepburn/Kunrei Romaji syllable currently being typed (`"k"`, `"sh"`, `"ch"`, `"ts"`, `"ky"`,
/// `"xt"`, `"lts"`, etc.).
///
/// Multi-syllable consonant runs like `"mr"`, `"mrsgkh"`, `"nhng"`, `"rgt"` return `false` so
/// Live Conversion immediately routes them through the consonant-subsequence shorthand lattice!
pub fn is_valid_romaji_onset(tail: &str) -> bool {
    matches!(
        tail,
        "" | "b"
            | "c"
            | "d"
            | "f"
            | "g"
            | "h"
            | "j"
            | "k"
            | "l"
            | "m"
            | "n"
            | "p"
            | "q"
            | "r"
            | "s"
            | "t"
            | "v"
            | "w"
            | "x"
            | "y"
            | "z"
            | "by"
            | "ch"
            | "cy"
            | "dh"
            | "dw"
            | "dy"
            | "fy"
            | "gw"
            | "gy"
            | "hy"
            | "jy"
            | "kw"
            | "ky"
            | "lt"
            | "lw"
            | "ly"
            | "my"
            | "ny"
            | "py"
            | "ry"
            | "sh"
            | "sy"
            | "th"
            | "ts"
            | "tw"
            | "ty"
            | "vy"
            | "wh"
            | "xt"
            | "xw"
            | "xy"
            | "zy"
            | "lts"
            | "xts"
    )
}

/// Returns `true` when a Japanese Romaji span contains vowel-omitted consonant shorthand
/// (either a pure consonant skeleton like `"nhng"`, unparsed internal consonants like
/// `"anmrsgkhni"` / `"tkyo"` / `"knnchwa"`, or a multi-consonant tail like `"anmr"` that is not
/// a single unfinished Romaji syllable onset).
pub fn span_is_japanese_shorthand(raw_jp: &str, stable_hira: &str, pending_tail: &str) -> bool {
    if romaji_fallback::is_pure_consonant_skeleton(raw_jp) {
        return true;
    }
    if stable_hira.chars().any(|c| c.is_ascii_alphabetic()) {
        return true;
    }
    !pending_tail.is_empty() && !is_valid_romaji_onset(&pending_tail.to_ascii_lowercase())
}

#[inline]
fn is_romaji_vowel_or_y(b: u8) -> bool {
    matches!(
        b.to_ascii_lowercase(),
        b'a' | b'i' | b'u' | b'e' | b'o' | b'y'
    )
}

fn has_valid_english_casing(slice: &str) -> bool {
    let mut chars = slice.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let rest: Vec<char> = chars.collect();
    if rest.is_empty() {
        return first.is_ascii_alphabetic();
    }
    let all_lower = first.is_ascii_lowercase() && rest.iter().all(|c| c.is_ascii_lowercase());
    let all_upper = first.is_ascii_uppercase() && rest.iter().all(|c| c.is_ascii_uppercase());
    let title_case = first.is_ascii_uppercase() && rest.iter().all(|c| c.is_ascii_lowercase());
    all_lower || all_upper || title_case
}

fn starts_with_japanese_particle_or_aux(rem_lower: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "ha", "ga", "wo", "ni", "de", "to", "mo", "no", "he", "ya", "ka", "yo", "ne", "na", "kara",
        "made", "yori", "dake", "shika", "bakari", "hodo", "nado", "suru", "shi", "shite", "shita",
        "shimasu", "shiyou", "sare", "dekiru", "desu", "da", "datta", "janai", "mitai", "rashii",
        "teki",
    ];
    for &p in PREFIXES {
        if rem_lower == p {
            return true;
        }
        if let Some(after) = rem_lower.strip_prefix(p) {
            // For 2-letter CV prefixes like `"de"`, `"ni"`, `"to"`, `"ha"`, `"ga"`, `"ka"`, `"no"`,
            // ensure `"de"` wasn't stolen from `"des"`? `"desu"` is also valid! What if `"ni"` is
            // followed by `"ma-ji"` (`mainnima-ji`) -> valid!
            if !after.is_empty() {
                return true;
            }
        }
    }
    if rem_lower.len() >= 2 && romaji_fallback::is_z_symbol_shortcut(&rem_lower[..2]) {
        return true;
    }
    if matches!(
        rem_lower.as_bytes().first().copied(),
        Some(b'.' | b',' | b'[' | b']' | b'?' | b'!')
    ) {
        return true;
    }
    // Also allow partial typing of a particle or `z`-symbol at the very end of the buffer (e.g. `google` + `d` or `google` + `z`)
    rem_lower.len() == 1
        && matches!(
            rem_lower.as_bytes()[0],
            b'h' | b'g' | b'w' | b'n' | b'd' | b't' | b'm' | b'y' | b'k' | b's' | b'z'
        )
}

fn ends_with_japanese_clause_boundary(jp_prefix_lower: &str) -> bool {
    if jp_prefix_lower.is_empty() {
        return true;
    }
    // `z`-prefix arrows & brackets (`zl` -> `→`, `z[` -> `『`, etc.) are clean clause/symbol boundaries!
    if jp_prefix_lower.len() >= 2 {
        let tail2 = &jp_prefix_lower[jp_prefix_lower.len() - 2..];
        if romaji_fallback::is_z_symbol_shortcut(tail2) {
            return true;
        }
    }
    if matches!(
        jp_prefix_lower.as_bytes()[jp_prefix_lower.len() - 1],
        b'.' | b',' | b'[' | b']' | b'/' | b'?' | b'!' | b'~'
    ) {
        return true;
    }
    let last = jp_prefix_lower.as_bytes()[jp_prefix_lower.len() - 1];
    // Must end on a completed vowel or explicit `'ん'` (`"nn"` / `"xn"`)
    if !matches!(last, b'a' | b'i' | b'u' | b'e' | b'o')
        && !jp_prefix_lower.ends_with("nn")
        && !jp_prefix_lower.ends_with("xn")
    {
        return false;
    }
    const SUFFIXES: &[&str] = &[
        "ha",
        "ga",
        "wo",
        "ni",
        "de",
        "to",
        "mo",
        "no",
        "he",
        "ya",
        "ka",
        "kara",
        "made",
        "yori",
        "kono",
        "sono",
        "ano",
        "dono",
        "ii",
        "yoi",
        "atarashii",
        "tsugino",
    ];
    SUFFIXES.iter().any(|&suf| jp_prefix_lower.ends_with(suf))
}

/// Detects hard opaque ASCII tokens at `raw[start..]` (URLs, paths `..`/`../`/`.\\`/`C:\`/`\\wsl`,
/// CLI `--flags`, `@mentions`, `$VARS`, code operators `->`/`!=`, `snake_case`, relative paths
/// `crates/halfcut-ime/src/lib.rs`, dotted filenames/versions `Cargo.toml`/`v2.3.2`, `2+` uppercase
/// acronyms `IME`, or mixed-case identifiers `GitHub`/`SweetIME`).
fn detect_opaque_ascii_span(
    raw: &str,
    start: usize,
    dict: Option<&MozcLatticeDict>,
) -> Option<usize> {
    let rest = &raw[start..];
    let bytes = rest.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    // Never swallow SKK / Google Japanese Input `z`-prefix symbol shortcuts (`zl` -> `→`, `z.` -> `…`, `z/` -> `・`, `z-` -> `〜`).
    if rest.len() >= 2 && romaji_fallback::is_z_symbol_shortcut(&rest[..2]) {
        return None;
    }

    let at_token_head = start == 0 || raw.as_bytes()[start - 1] == b' ';
    let token_len_to_space = bytes.iter().position(|&b| b == b' ').unwrap_or(bytes.len());
    let b0 = bytes[0];
    let b1 = bytes.get(1).copied().unwrap_or(0);
    let b2 = bytes.get(2).copied().unwrap_or(0);

    // 1. URLs (`http://`, `https://`, `ftp://`, `file://`, `ssh://`, `www.`)
    for scheme in ["https://", "http://", "ftp://", "file://", "ssh://", "www."] {
        if rest.len() >= scheme.len() && rest[..scheme.len()].eq_ignore_ascii_case(scheme) {
            return Some(start + token_len_to_space);
        }
    }

    // 2a. Backslash paths & escapes anywhere (`\\wsl.localhost\...`, `.\update.cmd`, `\n`)
    if b0 == b'\\' {
        return Some(start + token_len_to_space);
    }

    // 2b. Parent directory & range tokens (`..`, `...`, `../`, `..\`, `cd..`, `0..10`, `..=n`)
    //     Preserves casual trailing Japanese `souka..` (`そうか。。`) when preceded by lowercase JP without slashes.
    if b0 == b'.' && b1 == b'.' {
        let prev_is_ascii_ctx = start > 0 && {
            let pb = raw.as_bytes()[start - 1];
            pb.is_ascii_digit()
                || pb.is_ascii_uppercase()
                || pb.is_ascii_punctuation()
                || is_standalone_cli_2char_cmd(&raw[..start].to_ascii_lowercase())
        };
        if at_token_head || matches!(b2, b'/' | b'\\' | b'=') || prev_is_ascii_ctx {
            return Some(start + token_len_to_space);
        }
    }

    // 2c. Relative `./`, `.\`, `~/`, `~\` paths (at token head or after `=`, `:`, `(`, `[`, quotes)
    if (b0 == b'.' || b0 == b'~')
        && matches!(b1, b'/' | b'\\')
        && (at_token_head
            || (start > 0
                && matches!(
                    raw.as_bytes()[start - 1],
                    b'=' | b':' | b'(' | b'[' | b'"' | b'\''
                )))
    {
        return Some(start + token_len_to_space);
    }

    // 2d. Windows drive paths (`C:\...`, `C:/...`, `d:\...`)
    if at_token_head && b0.is_ascii_alphabetic() && b1 == b':' && matches!(b2, b'\\' | b'/') {
        return Some(start + token_len_to_space);
    }

    // 2e. CLI flags (`--flag`, `--`, `-v`, `-FromDir`, `-1`), Unix `/path`, `@mention`, `$VAR`, `#include`, `.dotfiles`
    if at_token_head {
        let is_cli_flag = b0 == b'-' && (b1 == b'-' || b1.is_ascii_alphanumeric());
        let is_slash_cmd =
            b0 == b'/' && (b1.is_ascii_alphanumeric() || matches!(b1, b'_' | b'.' | b'/'));
        let is_sigil = matches!(b0, b'@' | b'$' | b'#')
            && (b1.is_ascii_alphanumeric() || matches!(b1, b'_' | b'{' | b'(' | b'/'));
        let is_dotfile = b0 == b'.' && (b1.is_ascii_alphanumeric() || b1 == b'_');
        if is_cli_flag || is_slash_cmd || is_sigil || is_dotfile {
            return Some(start + token_len_to_space);
        }
    }

    // 2f. Multi-character code & shell operators (`->`, `=>`, `::`, `==`, `!=`, `<=`, `>=`, `&&`, `||`, `//`, `/*`, etc.)
    if matches!(
        (b0, b1),
        (b'-', b'>')
            | (b'=', b'>')
            | (b':', b':')
            | (b'=', b'=')
            | (b'!', b'=')
            | (b'<', b'=')
            | (b'>', b'=')
            | (b'&', b'&')
            | (b'|', b'|')
            | (b'+', b'=')
            | (b'-', b'=')
            | (b'*', b'=')
            | (b'/', b'=')
            | (b'/', b'/')
            | (b'/', b'*')
            | (b'*', b'/')
            | (b'<', b'<')
            | (b'>', b'>')
    ) {
        return Some(start + 2);
    }

    // 2g. Dedicated non-Japanese ASCII symbols (`_`, `:`, `;`, `"`, `` ` ``, `$`, `&`, `*`, `(`, `)`, `+`, `=`, `{`, `}`, `|`, `<`, `>`)
    //     Emits just the contiguous non-JP symbol run so both `"hello"` and `"(きょうは)"` -> `"(今日は)"` segment cleanly!
    if is_non_jp_ascii_symbol(b0)
        || (b0 == b'\'' && !(start > 0 && raw.as_bytes()[start - 1].eq_ignore_ascii_case(&b'n')))
    {
        let mut k = 1;
        while k < bytes.len() && is_non_jp_ascii_symbol(bytes[k]) {
            k += 1;
        }
        return Some(start + k);
    }

    // 3. Multi-uppercase acronym (`IME`, `API`, `WSL`, `GPU`): splits cleanly before lowercase JP (`IMEdekaku` -> `IME` + `dekaku`)!
    if bytes[0].is_ascii_uppercase() && bytes.get(1).is_some_and(|b| b.is_ascii_uppercase()) {
        let mut k = 2;
        while k < bytes.len() && (bytes[k].is_ascii_uppercase() || bytes[k].is_ascii_digit()) {
            k += 1;
        }
        return Some(start + k);
    }

    // 4. CamelCase / PascalCase with internal uppercase (`GitHub`, `SweetIME`, `macOS`, `iPhone`, `azooKey`)
    if bytes[0].is_ascii_alphabetic() {
        let mut alpha_end = 1;
        while alpha_end < bytes.len() && bytes[alpha_end].is_ascii_alphabetic() {
            alpha_end += 1;
        }
        let word = &rest[..alpha_end];
        if let Some(first_upper_rel) = word.as_bytes()[1..]
            .iter()
            .position(|b| b.is_ascii_uppercase())
            .map(|p| p + 1)
            && !(bytes[0].is_ascii_lowercase()
                && first_upper_rel >= 2
                && ends_with_japanese_clause_boundary(&word[..first_upper_rel]))
        {
            // Check if a prefix of `word` containing the last uppercase letter matches a known
            // English/brand word (e.g. `GitHubdekensaku` -> `GitHub` [0..6] + `dekensaku`!)
            let last_upper_rel = word
                .as_bytes()
                .iter()
                .rposition(|b| b.is_ascii_uppercase())
                .unwrap_or(0);
            for len in (last_upper_rel + 1)..=word.len() {
                let cand = word[..len].to_ascii_lowercase();
                let known = lookup_core_english(&cand)
                    || dict.is_some_and(|d| d.lookup_english_tier(&cand).is_some());
                if known
                    && (len == word.len()
                        || starts_with_japanese_particle_or_aux(&word[len..].to_ascii_lowercase()))
                {
                    return Some(start + len);
                }
            }
            return Some(start + alpha_end);
        }
    }

    // 5. Alphanumeric-headed paths, dotted filenames/versions, formatted numbers, and hyphenated/snake identifiers
    //    (`crates/halfcut-ime/src/lib.rs`, `dist\halfcut`, `Cargo.toml`, `v0.1.6`, `127.0.0.1:41919`,
    //     `3.14`, `1,000`, `halfcut-win-tsf`, `snake_case`, `mini8m`, `x86_64`).
    if bytes[0].is_ascii_alphanumeric() {
        let mut k = 0;
        let mut has_digit = false;
        let mut has_underscore = false;
        let mut has_internal_dot = false;
        let mut has_backslash = false;
        let mut has_digit_punct = false;
        let mut has_hyphen = false;
        let mut slash_count = 0usize;
        let mut last_non_alpha_end = 0usize;

        while k < bytes.len() {
            let b = bytes[k];
            if b.is_ascii_digit() {
                has_digit = true;
                k += 1;
                last_non_alpha_end = k;
            } else if b == b'_' {
                has_underscore = true;
                k += 1;
                last_non_alpha_end = k;
            } else if b == b'\\' {
                has_backslash = true;
                k += 1;
                last_non_alpha_end = k;
            } else if b == b'.'
                && k > 0
                && bytes.get(k + 1).is_some_and(|n| {
                    n.is_ascii_alphanumeric() || matches!(*n, b'.' | b'/' | b'\\' | b'_')
                })
            {
                has_internal_dot = true;
                k += 1;
                last_non_alpha_end = k;
            } else if k > 0
                && ((b == b','
                    && bytes[k - 1].is_ascii_digit()
                    && bytes.get(k + 1).is_some_and(|n| n.is_ascii_digit()))
                    || (b == b':'
                        && (has_digit || bytes[k - 1].is_ascii_digit())
                        && bytes.get(k + 1).is_some_and(|n| n.is_ascii_alphanumeric()))
                    || (b == b'%' && bytes[k - 1].is_ascii_digit()))
            {
                has_digit_punct = true;
                k += 1;
                last_non_alpha_end = k;
            } else if b == b'-'
                && k > 0
                && bytes.get(k + 1).is_some_and(|n| n.is_ascii_alphanumeric())
                && (has_digit
                    || has_underscore
                    || has_internal_dot
                    || has_backslash
                    || has_hyphen
                    || slash_count > 0
                    || bytes[0].is_ascii_uppercase()
                    || (k >= 3
                        && strict_native_romaji_to_hiragana(&rest[..k].to_ascii_lowercase())
                            .is_none()))
            {
                has_hyphen = true;
                k += 1;
                last_non_alpha_end = k;
            } else if b == b'/' && k > 0 {
                let first_seg_lower = rest[..k].to_ascii_lowercase();
                let rest_to_space = &rest[k + 1..token_len_to_space];
                let lookahead_has_path_marker = rest_to_space
                    .bytes()
                    .any(|c| matches!(c, b'/' | b'\\' | b'.' | b'_' | b'-') || c.is_ascii_digit());
                let is_ascii_dir = has_digit
                    || has_underscore
                    || has_internal_dot
                    || has_backslash
                    || has_hyphen
                    || slash_count > 0
                    || lookahead_has_path_marker
                    || is_path_root_dir_word(&first_seg_lower)
                    || (k >= 2 && strict_native_romaji_to_hiragana(&first_seg_lower).is_none());
                if is_ascii_dir {
                    slash_count += 1;
                    k += 1;
                    last_non_alpha_end = k;
                } else {
                    break;
                }
            } else if b.is_ascii_alphabetic() {
                k += 1;
            } else {
                break;
            }
        }

        // If a numeric/version token (e.g. `v0.1.6` or `3`) was immediately followed by a Japanese
        // particle or counter without a space (`v0.1.6nikoushin` -> `v0.1.6` + `に更新`, `3nichime` -> `3` + `日目`),
        // split cleanly right after the last digit!
        if last_non_alpha_end > 0
            && last_non_alpha_end < k
            && bytes[last_non_alpha_end - 1].is_ascii_digit()
        {
            let alpha_tail = rest[last_non_alpha_end..k].to_ascii_lowercase();
            let is_jp_counter_or_particle = starts_with_japanese_particle_or_aux(&alpha_tail)
                || [
                    "nichi", "kai", "ko", "nin", "sai", "ji", "jikan", "fun", "pun", "byou", "nen",
                    "gatsu", "en", "mai", "hon", "bon", "pon", "hiki", "biki", "piki", "tsu",
                ]
                .iter()
                .any(|c| alpha_tail.starts_with(c));
            if is_jp_counter_or_particle {
                k = last_non_alpha_end;
            }
        }

        if (has_digit
            || has_underscore
            || has_internal_dot
            || has_backslash
            || has_digit_punct
            || has_hyphen
            || slash_count > 0)
            && (at_token_head || bytes[0].is_ascii_digit() || bytes[0].is_ascii_uppercase())
        {
            return Some(start + k);
        }
    }

    None
}

fn lookup_english_tier_combined(lower: &str, dict: Option<&MozcLatticeDict>) -> Option<u8> {
    if lookup_core_english(lower) {
        return Some(1);
    }
    dict.and_then(|d| d.lookup_english_tier(lower))
}

fn has_english_prefix_combined(lower_prefix: &str, dict: Option<&MozcLatticeDict>) -> bool {
    has_core_english_prefix(lower_prefix)
        || dict.is_some_and(|d| d.has_english_prefix(lower_prefix))
}

/// Segments `raw_preedit` into Japanese and English spans using Joint JP-EN Viterbi DP.
pub fn segment_mixed_input<F>(
    raw_preedit: &str,
    dict: Option<&MozcLatticeDict>,
    auto_jpen: bool,
    mut learned_lookup: F,
) -> SegmentedInput
where
    F: FnMut(&str) -> Option<LearnedLangPref>,
{
    if raw_preedit.is_empty() {
        return SegmentedInput {
            spans: Vec::new(),
            mixed_yomi_live: String::new(),
            mixed_yomi_convert: String::new(),
            stable_convert_prefix: String::new(),
            pending_romaji_tail: String::new(),
            ends_with_english: false,
            is_all_english: false,
            has_shorthand: false,
            japanese_mora_count: 0,
        };
    }

    if !auto_jpen {
        let yomi_convert = romaji_fallback::romaji_to_hiragana_for_convert(raw_preedit);
        let (_, raw_tail, raw_stable_hira) = split_japanese_pending_tail(raw_preedit);
        let is_sh = span_is_japanese_shorthand(raw_preedit, &raw_stable_hira, raw_tail);
        let (pending_tail, stable_hira) = if is_sh {
            ("", yomi_convert.clone())
        } else {
            (raw_tail, raw_stable_hira)
        };
        let yomi_live = format!("{stable_hira}{pending_tail}");
        let morae = if is_sh {
            raw_preedit
                .chars()
                .filter(|c| c.is_ascii_alphabetic())
                .count()
                .max(count_japanese_morae(&stable_hira))
        } else {
            count_japanese_morae(&stable_hira)
        };
        return SegmentedInput {
            spans: vec![JpEnSpan::Japanese {
                raw: raw_preedit.to_string(),
                yomi_live: yomi_live.clone(),
                yomi_convert: yomi_convert.clone(),
                stable_yomi: stable_hira.clone(),
                pending_tail: pending_tail.to_string(),
            }],
            mixed_yomi_live: yomi_live,
            mixed_yomi_convert: yomi_convert,
            stable_convert_prefix: stable_hira,
            pending_romaji_tail: pending_tail.to_string(),
            ends_with_english: false,
            is_all_english: false,
            has_shorthand: is_sh,
            japanese_mora_count: morae,
        };
    }

    let n = raw_preedit.len();
    let bytes = raw_preedit.as_bytes();

    // If the entire string is a pure consonant shorthand skeleton (`nhng`, `rgt`, `kntw`) and NOT
    // a known English word / CLI command (`cd`, `ls`, `ssh`, `pwd`, `ghq`) or opaque token,
    // preserve it intact as a single Japanese span so Halfcut's consonant-shorthand lattice handles it.
    let raw_lower_whole = raw_preedit.to_ascii_lowercase();
    if romaji_fallback::is_pure_consonant_skeleton(raw_preedit)
        && !lookup_core_english(&raw_lower_whole)
        && !is_standalone_cli_2char_cmd(&raw_lower_whole)
        && !(raw_preedit
            .bytes()
            .any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
            && lookup_english_tier_combined(&raw_lower_whole, dict).is_some())
        && learned_lookup(&raw_lower_whole) != Some(LearnedLangPref::English)
    {
        return SegmentedInput {
            spans: vec![JpEnSpan::Japanese {
                raw: raw_preedit.to_string(),
                yomi_live: raw_preedit.to_string(),
                yomi_convert: raw_preedit.to_string(),
                stable_yomi: raw_preedit.to_string(),
                pending_tail: String::new(),
            }],
            mixed_yomi_live: raw_preedit.to_string(),
            mixed_yomi_convert: raw_preedit.to_string(),
            stable_convert_prefix: raw_preedit.to_string(),
            pending_romaji_tail: String::new(),
            ends_with_english: false,
            is_all_english: false,
            has_shorthand: true,
            japanese_mora_count: raw_preedit.len(),
        };
    }

    // Viterbi DP states over byte positions `0..=n` (input is ASCII bytes):
    // State 0 = Start / Neutral
    // State 1 = Japanese
    // State 2 = Inline English
    // State 3 = Spaced English Sentence (after `<EN> `)
    const INF: i64 = i64::MAX / 4;
    let mut dp = vec![[INF; 4]; n + 1];
    let mut back: Vec<[(usize, usize, bool); 4]> = vec![[(0, 0, false); 4]; n + 1];
    dp[0][0] = 0;

    for i in 0..n {
        let best_here = dp[i][0].min(dp[i][1]).min(dp[i][2]).min(dp[i][3]);
        if best_here >= INF / 2 {
            continue;
        }

        // A. Literal `' '` space transitions into State 3 (EnglishSentence)
        if bytes[i] == b' ' {
            let mut j = i + 1;
            while j < n && bytes[j] == b' ' {
                j += 1;
            }
            for prev_s in [2usize, 3, 0, 1] {
                if dp[i][prev_s] >= INF / 2 {
                    continue;
                }
                let step_cost = if prev_s == 2 || prev_s == 3 { 10 } else { 250 };
                let cand = dp[i][prev_s] + step_cost;
                if cand < dp[j][3] {
                    dp[j][3] = cand;
                    back[j][3] = (i, prev_s, true);
                }
            }
            continue;
        }

        // B. Hard opaque ASCII span (`https://...`, `../`, `--flag`, `IME`, `GitHub`, `Cargo.toml`)
        if let Some(opaque_end) = detect_opaque_ascii_span(raw_preedit, i, dict)
            && opaque_end > i
        {
            for prev_s in 0..4 {
                if dp[i][prev_s] >= INF / 2 {
                    continue;
                }
                let next_s = if prev_s == 3 { 3 } else { 2 };
                let switch_cost = if prev_s == 1 { 40 } else { 0 };
                let cand = dp[i][prev_s] + switch_cost + 20;
                if cand < dp[opaque_end][next_s] {
                    dp[opaque_end][next_s] = cand;
                    back[opaque_end][next_s] = (i, prev_s, true);
                }
            }
        }

        // B2. Spaced English / CLI command continuation (`State 3 -> State 3`):
        //     Once a literal `' '` space exists in `raw_preedit` (`State 3`, e.g. `"cd "`, `"git add "`,
        //     `"I want to go"`), keep punctuation/paths (`"."`, `".."`, `"~"`, `"-"`, `"/"`, `"!"`, `"?"`)
        //     and arbitrary CLI folder/branch arguments (`"cd sakura"`, `"mkdir mydir"`) in half-width ASCII!
        if dp[i][3] < INF / 2 {
            let tok_len = bytes[i..].iter().position(|&b| b == b' ').unwrap_or(n - i);
            if tok_len > 0 {
                let tok_end = i + tok_len;
                let tok = &raw_preedit[i..tok_end];
                let has_non_alpha = !tok.bytes().all(|b| b.is_ascii_alphabetic());
                let tok_cost = if has_non_alpha {
                    20 + 18 * (tok_len as i64)
                } else {
                    75 * (tok_len as i64)
                };
                let cand = dp[i][3] + tok_cost;
                if cand < dp[tok_end][3] {
                    dp[tok_end][3] = cand;
                    back[tok_end][3] = (i, 3, true);
                }
            }
        }

        // B3. Sentence punctuation directly attached to a pure-English head word (`"Hello,"` -> `"Hello, world!"`,
        //     `"Really?"`, `"Yes!"`), without affecting mixed JP+EN (`"これはGoogle?"` -> `"これはGoogle？"`).
        if dp[i][2] < INF / 2
            && back[i][2].0 == 0
            && matches!(bytes[i], b',' | b'.' | b'!' | b'?')
            && (i + 1 == n || bytes.get(i + 1) == Some(&b' '))
        {
            let cand = dp[i][2] + 25;
            if cand < dp[i + 1][2] {
                dp[i + 1][2] = cand;
                back[i + 1][2] = (i, 2, true);
            }
        }

        // C. Candidate English word edges `raw_preedit[i..j]`
        let max_en_end = (i + 32).min(n);
        for j in (i + 1)..=max_en_end {
            let b_last = bytes[j - 1];
            if !(b_last.is_ascii_alphabetic() || b_last == b'\'') {
                break;
            }
            let slice = &raw_preedit[i..j];
            if !has_valid_english_casing(slice) {
                continue;
            }
            let lower = slice.to_ascii_lowercase();
            let learned = learned_lookup(&lower);
            if learned == Some(LearnedLangPref::Japanese) {
                continue;
            }

            let at_left_space = i == 0 || bytes[i - 1] == b' ';
            let at_right_space = j == n || bytes[j] == b' ';
            let starts_upper = bytes[i].is_ascii_uppercase();

            // Check English sentence contractions (`don't`, `it's`, `I'm`, `can't`)
            let base_lower = lower
                .strip_suffix("'s")
                .or_else(|| lower.strip_suffix("'t"))
                .or_else(|| lower.strip_suffix("'m"))
                .or_else(|| lower.strip_suffix("'re"))
                .or_else(|| lower.strip_suffix("'ve"))
                .or_else(|| lower.strip_suffix("'ll"))
                .or_else(|| lower.strip_suffix("'d"))
                .unwrap_or(&lower);

            let is_cli_2char = is_standalone_cli_2char_cmd(&lower)
                && at_left_space
                && (j == n || matches!(bytes[j], b' ' | b'.' | b'/' | b'\\'));

            let tier = if learned == Some(LearnedLangPref::English) {
                Some(0u8)
            } else if is_cli_2char
                || (slice == "I" && (at_left_space && (j == n || bytes[j] == b' ')))
            {
                Some(1u8)
            } else {
                lookup_english_tier_combined(base_lower, dict)
            };

            // Also recognize an in-progress non-Romaji English prefix at the very tail (`j == n`),
            // e.g. `"googl"` on the way to `"google"` (`gl` cannot be Japanese Romaji!).
            let is_live_en_prefix = tier.is_none()
                && j == n
                && lower.len() >= 4
                && strict_native_romaji_to_hiragana(&lower).is_none()
                && has_english_prefix_combined(&lower, dict);

            let is_short_en = is_short_sentence_en_word(&lower);
            if tier.is_none() && !is_live_en_prefix && !is_short_en {
                continue;
            }

            let strict_hira = strict_native_romaji_to_hiragana(&lower);
            let is_phonotactically_non_jp =
                strict_hira.is_none() || (has_extended_romaji_spelling(&lower) && tier == Some(1));

            // Syllable-Onset Stealing Guard: in spaceless lowercase text, an English word ending
            // in a consonant must NEVER steal the onset consonant of a following vowel (`gawarui` != `ga`+`war`+`ui`)!
            if j < n && bytes[j] != b' ' {
                let last_c = lower.as_bytes()[lower.len() - 1];
                let next_c = bytes[j];
                let last_is_consonant = !matches!(last_c, b'a' | b'i' | b'u' | b'e' | b'o');
                if last_is_consonant && !starts_upper && is_romaji_vowel_or_y(next_c) {
                    continue;
                }
                if (last_c == b's' || last_c == b'c' || last_c == b't')
                    && next_c.eq_ignore_ascii_case(&b'h')
                {
                    continue;
                }
            }

            for prev_s in 0..4 {
                if dp[i][prev_s] >= INF / 2 {
                    continue;
                }
                let in_en_sentence = prev_s == 3 || (at_left_space && j < n && bytes[j] == b' ');

                if !in_en_sentence && learned != Some(LearnedLangPref::English) {
                    // Outside a spaced English sentence:
                    // 0. Vowelless lowercase SCOWL abbreviations (`mrs`, `dr`, `st`, `mt`, `ft`,
                    //    `cmd`, `src`, `tmp`) must NEVER hijack spaceless lowercase Japanese
                    //    consonant shorthand (`anmrsgkhni`, `sdgtrnink`) unless typed at `0..n`
                    //    as an exact core tech word (`ssh`, `ssl`, `ssd`, `tcp`, `sql`, `png`)!
                    let has_en_vowel = lower
                        .bytes()
                        .any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'));
                    if !starts_upper
                        && !has_en_vowel
                        && !is_cli_2char
                        && !(i == 0 && j == n && lookup_core_english(&lower))
                    {
                        continue;
                    }
                    // 1. Block 1–2 char words (`to`, `in`, `no`, `me`, `on`, `be`) unless `"I"` at `0..1` or CLI 2-char command (`cd`, `ls`)
                    if lower.len() < 3 && slice != "I" && !is_cli_2char {
                        continue;
                    }
                    if slice == "I" && !(i == 0 && j == n) {
                        continue;
                    }
                    // 2. Left boundary after Japanese must end on a grammatical JP particle/modifier boundary
                    if prev_s == 1 {
                        let (prev_i, _, _) = back[i][1];
                        let jp_span_lower = raw_preedit[prev_i..i].to_ascii_lowercase();
                        if !ends_with_japanese_clause_boundary(&jp_span_lower) {
                            continue;
                        }
                    }
                    // 3. Right boundary before Japanese must start with a JP particle/auxiliary
                    if j < n && bytes[j] != b' ' && !bytes[j].is_ascii_punctuation() {
                        let rem_lower = raw_preedit[j..].to_ascii_lowercase();
                        if !starts_with_japanese_particle_or_aux(&rem_lower) {
                            continue;
                        }
                    }
                    // 4. Protect native Japanese Romaji words (`made`, `take`, `make`, `name`, `tan`)!
                    if !is_phonotactically_non_jp && !starts_upper {
                        if lower.len() <= 3 {
                            continue;
                        }
                        let hira = strict_hira.as_deref().unwrap_or("");
                        let mozc_common = dict
                            .and_then(|d| d.min_exact_word_cost(hira))
                            .is_some_and(|cost| cost <= 5_400);
                        let allowed_tech = is_tech_particle_en_word(&lower)
                            && (i == 0 || prev_s == 1)
                            && !(lower == "node" && i > 0)
                            && (j < n
                                && starts_with_japanese_particle_or_aux(
                                    &raw_preedit[j..].to_ascii_lowercase(),
                                ));
                        if mozc_common && !allowed_tech {
                            continue;
                        }
                        // Without a loaded Mozc dict, only allow 4+ char Romaji-valid words if in `TECH_PARTICLE_EN_WORDS`
                        if dict.is_none()
                            && !allowed_tech
                            && !matches!(
                                lower.as_str(),
                                "open"
                                    | "feature"
                                    | "gemini"
                                    | "openai"
                                    | "ubuntu"
                                    | "fedora"
                                    | "youtube"
                            )
                        {
                            continue;
                        }
                    }
                }

                let tier_cost: i64 = match tier {
                    Some(0) => 10, // User-learned English via ZBT!
                    Some(1) => 45 * (slice.len() as i64),
                    Some(2) => 60 * (slice.len() as i64),
                    Some(3) => 80 * (slice.len() as i64),
                    _ if is_short_en && in_en_sentence => 50 * (slice.len() as i64),
                    _ if is_live_en_prefix => 95 * (slice.len() as i64),
                    _ => continue,
                };
                let switch_cost = match prev_s {
                    0 | 3 => 0,
                    2 => {
                        if at_left_space {
                            0
                        } else {
                            180
                        }
                    }
                    1 => 55,
                    _ => 0,
                };
                let next_s = if in_en_sentence || at_right_space && prev_s == 3 {
                    3
                } else {
                    2
                };
                let cand = dp[i][prev_s] + switch_cost + tier_cost;
                if cand < dp[j][next_s] {
                    dp[j][next_s] = cand;
                    back[j][next_s] = (i, prev_s, true);
                }
            }
        }

        // D. Candidate Japanese Romaji edges `raw_preedit[i..j]` (no spaces, no multi-uppercase)
        for j in (i + 1)..=n {
            let b_cur = bytes[j - 1];
            if b_cur == b' ' {
                break;
            }
            // Stop Japanese span if a 2+ char uppercase acronym or URL starts inside `[i..j]`
            if j > i + 1 && bytes[j - 2].is_ascii_uppercase() && bytes[j - 1].is_ascii_uppercase() {
                break;
            }

            let jp_slice = &raw_preedit[i..j];
            // Single uppercase at start of Japanese (`Kyouha`) is allowed, internal uppercase (`GitHub`) is not.
            if jp_slice.as_bytes()[1..]
                .iter()
                .any(|b| b.is_ascii_uppercase())
            {
                break;
            }

            let (_, pending_tail, stable_hira) = split_japanese_pending_tail(jp_slice);
            let unparsed_alpha = stable_hira
                .chars()
                .filter(|c| c.is_ascii_alphabetic())
                .count();
            let pending_penalty = if j == n {
                (pending_tail.len() as i64) * 75
            } else {
                // Mid-string unparsed trailing consonant (`j < n`) is heavily penalized!
                (pending_tail.len() as i64) * 450
            };
            let unparsed_penalty = (unparsed_alpha as i64) * 420;
            // Mild penalty for English-leaning letters (`l`, `q`, `v`, non-`ch` `c`) inside Japanese
            // (exempting `zl` -> `→`!).
            let jp_lower = jp_slice.to_ascii_lowercase();
            let jp_bytes = jp_lower.as_bytes();
            let mut exotic_romaji_penalty: i64 = 0;
            for idx in 0..jp_bytes.len().saturating_sub(1) {
                let w0 = jp_bytes[idx];
                let w1 = jp_bytes[idx + 1];
                let is_zl = w0 == b'l' && idx > 0 && jp_bytes[idx - 1] == b'z';
                if (!is_zl && matches!(w0, b'l' | b'q' | b'v'))
                    || (w0 == b'c' && w1 != b'h')
                    || ((w0 == b't' || w0 == b'w') && w1 == b'h')
                {
                    exotic_romaji_penalty += 160;
                }
            }

            let base_jp_cost = 62 * (jp_slice.len() as i64)
                + unparsed_penalty
                + pending_penalty
                + exotic_romaji_penalty;

            for prev_s in 0..4 {
                if dp[i][prev_s] >= INF / 2 {
                    continue;
                }
                let switch_cost = match prev_s {
                    0 | 1 => 0,
                    // Zero switch penalty when Japanese attaches to inline English via a particle (`google|で`, `meeting|を`)!
                    2 => {
                        if starts_with_japanese_particle_or_aux(&jp_slice.to_ascii_lowercase()) {
                            0
                        } else {
                            220
                        }
                    }
                    // High switch penalty after a spaced English sentence (`"I want "` -> `"to"` stays English!)
                    3 => 520,
                    _ => 0,
                };
                let cand = dp[i][prev_s] + switch_cost + base_jp_cost;
                if cand < dp[j][1] {
                    dp[j][1] = cand;
                    back[j][1] = (i, prev_s, false);
                }
            }
        }
    }

    // Backtrack winning state at `n` (tie-breaking slightly in favor of Japanese `1` on exact ties)
    let mut best_s = 1usize;
    let mut best_cost = dp[n][1];
    for s in [2usize, 3, 0] {
        if dp[n][s] < best_cost {
            best_cost = dp[n][s];
            best_s = s;
        }
    }

    if best_cost >= INF / 2 {
        // Fallback: whole string as literal English/ASCII
        return SegmentedInput {
            spans: vec![JpEnSpan::English {
                raw: raw_preedit.to_string(),
            }],
            mixed_yomi_live: raw_preedit.to_string(),
            mixed_yomi_convert: raw_preedit.to_string(),
            stable_convert_prefix: raw_preedit.to_string(),
            pending_romaji_tail: String::new(),
            ends_with_english: true,
            is_all_english: true,
            has_shorthand: false,
            japanese_mora_count: 0,
        };
    }

    let mut raw_pieces: Vec<(usize, usize, bool)> = Vec::new();
    let mut cur_pos = n;
    let mut cur_s = best_s;
    while cur_pos > 0 {
        let (prev_pos, prev_s, is_en) = back[cur_pos][cur_s];
        if let Some(last) = raw_pieces.last_mut()
            && last.2 == is_en
            && last.0 == cur_pos
        {
            last.0 = prev_pos;
        } else {
            raw_pieces.push((prev_pos, cur_pos, is_en));
        }
        cur_pos = prev_pos;
        cur_s = prev_s;
    }
    raw_pieces.reverse();

    let mut spans = Vec::with_capacity(raw_pieces.len());
    let mut mixed_yomi_live = String::with_capacity(raw_preedit.len() * 3);
    let mut mixed_yomi_convert = String::with_capacity(raw_preedit.len() * 3);
    let mut stable_convert_prefix = String::with_capacity(raw_preedit.len() * 3);
    let mut pending_romaji_tail = String::new();
    let mut japanese_mora_count = 0usize;
    let mut has_jp = false;
    let mut has_en = false;
    let mut has_shorthand = false;

    let piece_count = raw_pieces.len();
    for (idx, &(s_idx, e_idx, is_en)) in raw_pieces.iter().enumerate() {
        let is_last = idx + 1 == piece_count;
        let sub = &raw_preedit[s_idx..e_idx];
        if is_en {
            has_en = true;
            mixed_yomi_live.push_str(sub);
            mixed_yomi_convert.push_str(sub);
            stable_convert_prefix.push_str(sub);
            spans.push(JpEnSpan::English {
                raw: sub.to_string(),
            });
        } else {
            has_jp = true;
            let yomi_conv = romaji_fallback::romaji_to_hiragana_for_convert(sub);
            if is_last {
                let (_, raw_tail, raw_stable_hira) = split_japanese_pending_tail(sub);
                let is_sh = span_is_japanese_shorthand(sub, &raw_stable_hira, raw_tail);
                if is_sh {
                    has_shorthand = true;
                }
                let (tail, stable_hira) = if is_sh {
                    ("", yomi_conv.clone())
                } else {
                    (raw_tail, raw_stable_hira)
                };
                let live_piece = format!("{stable_hira}{tail}");
                let span_morae = if is_sh {
                    sub.chars()
                        .filter(|c| c.is_ascii_alphabetic())
                        .count()
                        .max(count_japanese_morae(&stable_hira))
                } else {
                    count_japanese_morae(&stable_hira)
                };
                japanese_mora_count += span_morae;
                mixed_yomi_live.push_str(&live_piece);
                mixed_yomi_convert.push_str(&yomi_conv);
                stable_convert_prefix.push_str(&stable_hira);
                pending_romaji_tail = tail.to_string();
                spans.push(JpEnSpan::Japanese {
                    raw: sub.to_string(),
                    yomi_live: live_piece,
                    yomi_convert: yomi_conv,
                    stable_yomi: stable_hira,
                    pending_tail: tail.to_string(),
                });
            } else {
                if yomi_conv.chars().any(|c| c.is_ascii_alphabetic()) {
                    has_shorthand = true;
                }
                japanese_mora_count += count_japanese_morae(&yomi_conv);
                mixed_yomi_live.push_str(&yomi_conv);
                mixed_yomi_convert.push_str(&yomi_conv);
                stable_convert_prefix.push_str(&yomi_conv);
                spans.push(JpEnSpan::Japanese {
                    raw: sub.to_string(),
                    yomi_live: yomi_conv.clone(),
                    yomi_convert: yomi_conv.clone(),
                    stable_yomi: yomi_conv,
                    pending_tail: String::new(),
                });
            }
        }
    }

    let ends_with_english = matches!(spans.last(), Some(JpEnSpan::English { .. }));
    let is_all_english = has_en && !has_jp;

    SegmentedInput {
        spans,
        mixed_yomi_live,
        mixed_yomi_convert,
        stable_convert_prefix,
        pending_romaji_tail,
        ends_with_english,
        is_all_english,
        has_shorthand,
        japanese_mora_count,
    }
}

/// Converts Hiragana/Katakana text into Full-width Katakana (`F7`).
pub fn to_fullwidth_katakana(s: &str) -> String {
    romaji_fallback::hiragana_to_katakana(s)
}

/// Converts Hiragana/Katakana/ASCII text into Half-width Katakana (`F8`).
pub fn to_halfwidth_katakana(s: &str) -> String {
    let full_kata = romaji_fallback::hiragana_to_katakana(s);
    let mut out = String::with_capacity(full_kata.len());
    for ch in full_kata.chars() {
        let mapped = match ch {
            'ア' => "ｱ",
            'イ' => "ｲ",
            'ウ' => "ｳ",
            'エ' => "ｴ",
            'オ' => "ｵ",
            'カ' => "ｶ",
            'キ' => "ｷ",
            'ク' => "ｸ",
            'ケ' => "ｹ",
            'コ' => "ｺ",
            'サ' => "ｻ",
            'シ' => "ｼ",
            'ス' => "ｽ",
            'セ' => "ｾ",
            'ソ' => "ｿ",
            'タ' => "ﾀ",
            'チ' => "ﾁ",
            'ツ' => "ﾂ",
            'テ' => "ﾃ",
            'ト' => "ﾄ",
            'ナ' => "ﾅ",
            'ニ' => "ﾆ",
            'ヌ' => "ﾇ",
            'ネ' => "ﾈ",
            'ノ' => "ﾉ",
            'ハ' => "ﾊ",
            'ヒ' => "ﾋ",
            'フ' => "ﾌ",
            'ヘ' => "ﾍ",
            'ホ' => "ﾎ",
            'マ' => "ﾏ",
            'ミ' => "ﾐ",
            'ム' => "ﾑ",
            'メ' => "ﾒ",
            'モ' => "ﾓ",
            'ヤ' => "ﾔ",
            'ユ' => "ﾕ",
            'ヨ' => "ﾖ",
            'ラ' => "ﾗ",
            'リ' => "ﾘ",
            'ル' => "ﾙ",
            'レ' => "ﾚ",
            'ロ' => "ﾛ",
            'ワ' => "ﾜ",
            'ヲ' => "ｦ",
            'ン' => "ﾝ",
            'ァ' => "ｧ",
            'ィ' => "ｨ",
            'ゥ' => "ｩ",
            'ェ' => "ｪ",
            'ォ' => "ｫ",
            'ャ' => "ｬ",
            'ュ' => "ｭ",
            'ョ' => "ｮ",
            'ッ' => "ｯ",
            'ガ' => "ｶﾞ",
            'ギ' => "ｷﾞ",
            'グ' => "ｸﾞ",
            'ゲ' => "ｹﾞ",
            'ゴ' => "ｺﾞ",
            'ザ' => "ｻﾞ",
            'ジ' => "ｼﾞ",
            'ズ' => "ｽﾞ",
            'ゼ' => "ｾﾞ",
            'ゾ' => "ｿﾞ",
            'ダ' => "ﾀﾞ",
            'ヂ' => "ﾁﾞ",
            'ヅ' => "ﾂﾞ",
            'デ' => "ﾃﾞ",
            'ド' => "ﾄﾞ",
            'バ' => "ﾊﾞ",
            'ビ' => "ﾋﾞ",
            'ブ' => "ﾌﾞ",
            'ベ' => "ﾍﾞ",
            'ボ' => "ﾎﾞ",
            'パ' => "ﾊﾟ",
            'ピ' => "ﾋﾟ",
            'プ' => "ﾌﾟ",
            'ペ' => "ﾍﾟ",
            'ポ' => "ﾎﾟ",
            'ヴ' => "ｳﾞ",
            'ー' => "ｰ",
            '。' => "｡",
            '、' => "､",
            '「' => "｢",
            '」' => "｣",
            '・' => "･",
            _ => "",
        };
        if !mapped.is_empty() {
            out.push_str(mapped);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Converts ASCII text into Full-width Alphanumeric (`F9`).
pub fn to_fullwidth_ascii(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if ch == ' ' {
                '\u{3000}'
            } else if ('!'..='~').contains(&ch) {
                char::from_u32((ch as u32) - 0x21 + 0xFF01).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_jpen_segments_google_meeting_git_and_english_sentences() {
        let s1 = segment_mixed_input("kyouhagoogledekensaku", None, true, |_| None);
        assert_eq!(s1.mixed_yomi_convert, "きょうはgoogleでけんさく");
        assert!(!s1.ends_with_english);

        let s2 = segment_mixed_input("ashitanomeetingwotsuika", None, true, |_| None);
        assert_eq!(s2.mixed_yomi_convert, "あしたのmeetingをついか");

        let s3 = segment_mixed_input("Googlehakensaku", None, true, |_| None);
        assert_eq!(s3.mixed_yomi_convert, "Googleはけんさく");

        let s4 = segment_mixed_input("everybodydeenjoyshiyouze", None, true, |_| None);
        assert_eq!(s4.mixed_yomi_convert, "everybodyでenjoyしようぜ");

        let s5 = segment_mixed_input("I want to go to the park", None, true, |_| None);
        assert_eq!(s5.mixed_yomi_convert, "I want to go to the park");
        assert!(s5.is_all_english);
        assert!(s5.ends_with_english);

        let s6 = segment_mixed_input("git commit --amend", None, true, |_| None);
        assert_eq!(s6.mixed_yomi_convert, "git commit --amend");
        assert!(s6.is_all_english);
        assert!(s6.ends_with_english);

        let s7 = segment_mixed_input("https://github.com/mikan-919/halfcut", None, true, |_| None);
        assert_eq!(
            s7.mixed_yomi_convert,
            "https://github.com/mikan-919/halfcut"
        );
        assert!(s7.is_all_english);
    }

    #[test]
    fn native_japanese_words_never_suffer_false_english_splits() {
        // Must NEVER split `kotomade` (`made`), `not`, `tan`, or `gawarui` (`war|ui`)!
        // (`totannni` uses 3 `'n'`s for `'ん' + 'に'`, while `tannin` with 2 `'n'`s is `'たんいん'`!)
        let long_jp = segment_mixed_input(
            "itttakotononaikotomadeittekurunototannniseidogawarui",
            None,
            true,
            |_| None,
        );
        assert_eq!(
            long_jp.mixed_yomi_convert,
            "いっったことのないことまでいってくるのとたんにせいどがわるい"
        );

        // Verify `nn` + vowel commits `'ん'` + `あ/い/う/え/お`, and `xn` commits `'ん'`!
        assert_eq!(
            segment_mixed_input("rennai", None, true, |_| None).mixed_yomi_convert,
            "れんあい"
        );
        assert_eq!(
            segment_mixed_input("tannin", None, true, |_| None).mixed_yomi_convert,
            "たんいん"
        );
        assert_eq!(
            segment_mixed_input("rexnai", None, true, |_| None).mixed_yomi_convert,
            "れんあい"
        );
        assert!(!long_jp.ends_with_english);

        // Accidental single-letter Shift on Japanese (`Kyouha`) still normalizes to Japanese!
        let kyou = segment_mixed_input("Kyouha", None, true, |_| None);
        assert_eq!(kyou.mixed_yomi_convert, "きょうは");

        // `tte` -> `って`, `imasen` -> `いません`, `ikunode` -> `いくので`
        assert_eq!(
            segment_mixed_input("tte", None, true, |_| None).mixed_yomi_convert,
            "って"
        );
        assert_eq!(
            segment_mixed_input("imasen", None, true, |_| None).mixed_yomi_convert,
            "いません"
        );
        assert_eq!(
            segment_mixed_input("ikunode", None, true, |_| None).mixed_yomi_convert,
            "いくので"
        );

        // Consonant shorthand skeletons & partial vowel-omission spans stay intact as shorthand!
        let nhng = segment_mixed_input("nhng", None, true, |_| None);
        assert_eq!(nhng.mixed_yomi_convert, "nhng");
        assert!(!nhng.is_all_english);
        assert!(nhng.has_shorthand);

        let anmr = segment_mixed_input("anmrsgkhni", None, true, |_| None);
        assert!(!anmr.is_all_english);
        assert!(!anmr.ends_with_english);
        assert!(anmr.has_shorthand);

        let anmr_prefix = segment_mixed_input("anmr", None, true, |_| None);
        assert!(anmr_prefix.has_shorthand);
        assert!(anmr_prefix.pending_romaji_tail.is_empty());

        // Normal trailing 1-2 byte Romaji onsets (`k`, `sh`, `ts`) are NOT flagged as shorthand!
        let kyouhak = segment_mixed_input("kyouhak", None, true, |_| None);
        assert!(!kyouhak.has_shorthand);
        assert_eq!(kyouhak.pending_romaji_tail, "k");
    }

    #[test]
    fn mora_counting_and_transliteration_helpers_work() {
        assert_eq!(count_japanese_morae("あ"), 1);
        assert_eq!(count_japanese_morae("きょ"), 1);
        assert_eq!(count_japanese_morae("えー"), 1);
        assert_eq!(count_japanese_morae("ん？"), 1);
        assert_eq!(count_japanese_morae("きょう"), 2);
        assert_eq!(count_japanese_morae("って"), 2);

        assert_eq!(to_halfwidth_katakana("きょうはガパ"), "ｷｮｳﾊｶﾞﾊﾟ");
        assert_eq!(to_fullwidth_ascii("Git 1"), "Ｇｉｔ\u{3000}１");

        // SKK / Google Japanese Input `z`-prefix arrows & symbols in Japanese and mixed JP+EN
        let zl_only = segment_mixed_input("zl", None, true, |_| None);
        assert_eq!(zl_only.mixed_yomi_convert, "→");
        assert!(!zl_only.is_all_english);
        assert!(!zl_only.has_shorthand);

        let arrows_clause = segment_mixed_input("migizlhidarizh", None, true, |_| None);
        assert_eq!(arrows_clause.mixed_yomi_convert, "みぎ→ひだり←");

        let en_arrow_en = segment_mixed_input("googlezlgithub", None, true, |_| None);
        assert_eq!(en_arrow_en.mixed_yomi_convert, "google→github");
    }

    #[test]
    fn contextual_symbol_path_and_cli_auto_conversion_preserves_japanese_punctuation() {
        // Parent directory & shell navigation (`..`, `../`, `..\`, `cd ..`, `cd..`, `cd ~`, `cd -`, `cd /`)
        for cmd in [
            "..",
            "../",
            "..\\",
            "../..",
            "./",
            ".\\",
            "~/",
            "~\\",
            "cd",
            "cd .",
            "cd ..",
            "cd ../..",
            "cd ..\\..",
            "cd..",
            "cd ~",
            "cd -",
            "cd /",
            "cd sakura",
            "ls -la ../dist",
            "git add .",
            ".\\packaging\\windows\\update.cmd -FromDir .\\dist\\halfcut-windows-x86_64 -SelfElevate",
            "C:\\Program Files\\halfcut",
            "\\\\wsl.localhost\\nix_0\\home\\nixos",
            "crates/halfcut-ime/src/lib.rs",
            "packaging/windows/update.cmd",
            "halfcut-win-tsf",
            "fn main() -> i32",
            "a != b && c >= 0",
            "Hello, world!",
            "I want to go to the park.",
            "What is this?",
        ] {
            let seg = segment_mixed_input(cmd, None, true, |_| None);
            assert_eq!(seg.mixed_yomi_convert, cmd, "failed on `{cmd}`");
            assert!(seg.is_all_english, "expected is_all_english on `{cmd}`");
            assert!(
                seg.ends_with_english,
                "expected ends_with_english on `{cmd}`"
            );
        }

        // Japanese punctuation, Katakana prolonged sound `ー`, `・`, `「」`, `z.`/`zl`, and shorthands remain 100% intact!
        assert_eq!(
            segment_mixed_input("kyouha,iitenkidesu.", None, true, |_| None).mixed_yomi_convert,
            "きょうは、いいてんきです。"
        );
        assert_eq!(
            segment_mixed_input("ra-men", None, true, |_| None).mixed_yomi_convert,
            "らーめん"
        );
        assert_eq!(
            segment_mixed_input("ko-hi-", None, true, |_| None).mixed_yomi_convert,
            "こーひー"
        );
        assert_eq!(
            segment_mixed_input("mane-ja-", None, true, |_| None).mixed_yomi_convert,
            "まねーじゃー"
        );
        assert_eq!(
            segment_mixed_input("toukyou/oosaka", None, true, |_| None).mixed_yomi_convert,
            "とうきょう・おおさか"
        );
        assert_eq!(
            segment_mixed_input("[konnnichiha]", None, true, |_| None).mixed_yomi_convert,
            "「こんにちは」"
        );
        assert_eq!(
            segment_mixed_input("korehaGoogle?", None, true, |_| None).mixed_yomi_convert,
            "これはGoogle？"
        );
        assert_eq!(
            segment_mixed_input("v0.1.6nikoushin", None, true, |_| None).mixed_yomi_convert,
            "v0.1.6にこうしん"
        );
        assert_eq!(
            segment_mixed_input("3nichime", None, true, |_| None).mixed_yomi_convert,
            "3にちめ"
        );
        assert_eq!(
            segment_mixed_input("(kyouha)", None, true, |_| None).mixed_yomi_convert,
            "(きょうは)"
        );
        assert_eq!(
            segment_mixed_input("z.", None, true, |_| None).mixed_yomi_convert,
            "…"
        );
        let rgt = segment_mixed_input("rgt", None, true, |_| None);
        assert!(rgt.has_shorthand && !rgt.is_all_english);
    }

    #[test]
    fn extended_japanese_romaji_and_common_english_words_coexist() {
        // Extended valid Japanese romaji (`l`-row, `v`-row, `th`/`dh`/`wh`/`qw`/`tw`/`dw`)
        assert_eq!(strict_native_romaji_to_hiragana("la"), Some("ぁ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("ltu"), Some("っ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("ltsu"), Some("っ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("lka"), Some("ヵ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("lke"), Some("ヶ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("va"), Some("ゔぁ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("vu"), Some("ゔ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("tha"), Some("てゃ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("thi"), Some("てぃ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("dhi"), Some("でぃ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("whi"), Some("うぃ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("qwa"), Some("くぁ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("twa"), Some("とぁ".to_string()));
        assert_eq!(strict_native_romaji_to_hiragana("dwa"), Some("どぁ".to_string()));

        // Common English words must stay English under auto JP/EN segmentation
        for en in [
            "level", "love", "the", "this", "what", "very", "video", "google", "linux",
        ] {
            let seg = segment_mixed_input(en, None, true, |_| None);
            assert_eq!(seg.mixed_yomi_convert, en, "expected English for `{en}`");
            assert!(seg.is_all_english, "expected is_all_english for `{en}`");
        }
    }
}
