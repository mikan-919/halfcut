{
  description = "Halfcut — Formally verified O(1)-memory neural Japanese IME in Rattle + AnTT";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      # Expose only `bazel` and `bazelisk` without `pkgs.bazelisk/bin/sha256sum` shadowing GNU coreutils.
      bazelBin = pkgs.runCommand "bazelisk-only" { } ''
        mkdir -p $out/bin
        ln -s ${pkgs.bazelisk}/bin/bazelisk $out/bin/bazelisk
        ln -s ${pkgs.bazelisk}/bin/bazelisk $out/bin/bazel
      '';
    in
    {
      devShells.${system}.default = pkgs.mkShell {
        packages = [
          pkgs.coreutils
          pkgs.findutils
          pkgs.diffutils
          pkgs.gnused
          pkgs.gnugrep
          pkgs.gawk
          bazelBin
          pkgs.rustup
          pkgs.gcc
          pkgs.binutils
          pkgs.gnumake
          pkgs.git
          pkgs.ripgrep
          pkgs.util-linux
        ];

        shellHook = ''
          export PATH="$HOME/.cargo/bin:$PATH"
        '';
      };
    };
}
