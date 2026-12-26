{
  description = "VectorCraft: open-source vector illustration app in Rust";

  inputs = {
    # VectorCraft needs edition 2024 and rustc ≥ 1.100 (workspace `rust-version`). nixpkgs-unstable's default
    # `rustc` is still 1.99, so the flake builds with its `rust_1_100` toolchain. Consumers on a
    # release channel need a nixpkgs that has `rust_1_100`:
    # `inputs.vectorcraft.inputs.nixpkgs.follows = "nixpkgs";`
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

    # Optional build input of the repository: the fonts that the build embeds when `CRAFT_FONTS_DIR`
    # is set. Official releases always build with them; without them everything works but some
    # scripts have no glyphs. Pinned to `craft-fonts-ref` in
    # .github/workflows/release.yml: when that moves, change the URL here and run
    # `nix flake update craft-fonts`.
    craft-fonts = {
      url = "github:storytold/craft-fonts/16bbfc3d451fad51971ca3f2a28c1e69e279b67c";
      flake = false;
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      craft-fonts,
    }:
    let
      inherit (nixpkgs) lib;

      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];

      # The AppStream metadata carries a release date. The flake source's own commit date is
      # reproducible, unlike "now"; a tarball or dirty tree without one falls back to the epoch.
      buildDate =
        let
          d = self.lastModifiedDate or "";
        in
        if builtins.stringLength d >= 8 then
          "${builtins.substring 0 4 d}-${builtins.substring 4 2 d}-${builtins.substring 6 2 d}"
        else
          "1970-01-01";

      packageArgs = {
        inherit craft-fonts buildDate;
      };

      # The toolchain: nixpkgs' default rustc lags the workspace `rust-version`, so use the pinned release.
      rustFor = pkgs: pkgs.rust_1_100.packages.stable;
      mkPackage =
        pkgs:
        pkgs.callPackage ./nix/package.nix (
          packageArgs
          // {
            rustPlatform = pkgs.makeRustPlatform { inherit (rustFor pkgs) cargo rustc; };
          }
        );

      forAllSystems = f: lib.genAttrs systems (system: f (import nixpkgs { inherit system; }) system);
    in
    {
      packages = forAllSystems (
        pkgs: _:
        let
          vectorcraft = mkPackage pkgs;
        in
        {
          inherit vectorcraft;
          default = vectorcraft;
        }
      );

      # `nixpkgs.overlays = [ inputs.vectorcraft.overlays.default ]` → `pkgs.vectorcraft` everywhere.
      overlays.default = final: _prev: {
        vectorcraft = mkPackage final;
      };

      apps = forAllSystems (
        _: system: {
          default = {
            type = "app";
            program = lib.getExe self.packages.${system}.vectorcraft;
            meta.description = self.packages.${system}.vectorcraft.meta.description;
          };
        }
      );

      devShells = forAllSystems (
        pkgs: system:
        let
          vectorcraft = self.packages.${system}.vectorcraft;
        in
        {
          default = pkgs.mkShell (
            {
              # The package's own native inputs, so `cargo build` in the shell needs no extra setup.
              inputsFrom = [ vectorcraft ];
              packages =
                with pkgs;
                [
                  rust-analyzer
                ]
                ++ (with (rustFor pkgs); [
                  cargo
                  rustc
                  clippy
                  rustfmt
                ]);
              # `cargo run` dlopens the Vulkan loader, libwayland and libxkbcommon like the packaged binary.
              LD_LIBRARY_PATH = lib.makeLibraryPath vectorcraft.passthru.runtimeLibs;
              RUST_BACKTRACE = "1";
            }
            // lib.optionalAttrs (craft-fonts != null) {
              # Embedded fonts in `cargo run` too; build.rs reads this as CRAFT_FONTS_DIR.
              CRAFT_FONTS_DIR = toString craft-fonts;
            }
          );
        }
      );

      checks = forAllSystems (
        pkgs: system: {
          vectorcraft = self.packages.${system}.vectorcraft;

          # `nix fmt` formats the tree; this keeps the Nix files formatted.
          formatting =
            pkgs.runCommand "vectorcraft-nix-formatting" { nativeBuildInputs = [ pkgs.nixfmt ]; }
              ''
                nixfmt --check ${./flake.nix} ${./nix}
                touch $out
              '';
        }
      );

      # `nix fmt` formats the whole tree (treefmt-based, nixfmt for *.nix); explicit paths also work.
      formatter = forAllSystems (pkgs: _: pkgs.nixfmt-tree);
    };
}
